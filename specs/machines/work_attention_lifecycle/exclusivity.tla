---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Pause " \o IF ((OptionU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Resume " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Supersede " \o IF ((0..2) # {} /\ (WorkAttentionBindingKeyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Stop " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyAttentionEligibility " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyAttentionAuthority " \o IF ((AttentionDelegatedAuthorityValues) # {} /\ (WorkAttentionModeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyAttentionWeighing " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveDependencyReady " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RestoreUnadmittedDependency " \o IF ((0..2) # {} /\ (AttentionWeighingRecordValues) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MarkAttentionUnweighed " \o IF ((0..2) # {} /\ (AttentionWriteAttributionValues) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:WeighAttentionPursuerWrite " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BindAttentionClaim " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordAttentionTurnStart " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordAttentionTurnCompleted " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:InitializeAttentionWeighing " \o IF ((0..2) # {} /\ (AttentionBindingCreatorValues) # {} /\ (AttentionWeighingOriginValues) # {} /\ (AttentionWeighingRecordValues) # {} /\ (WorkAttentionModeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:WithdrawAttentionTurnStart " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReconcileAttentionWeighing " \o IF ((0..2) # {} /\ (AttentionReconciliationGrantValues) # {} /\ (AttentionReconciliationScopeValues) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyAttentionAttempt " \o IF ((0..2) # {} /\ (AttentionHandoverDeduplicationValues) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveAttentionContinuity " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (OptionU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordAttentionTurnEnded " \o IF ((0..2) # {} /\ (AttentionRunTerminalValues) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_PauseActive(expected_revision) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)

GuardEnabled_PausePaused(expected_revision) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)

GuardEnabled_ResumePaused(expected_revision) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)

GuardEnabled_SupersedeActive(expected_revision) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)

GuardEnabled_SupersedePaused(expected_revision) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)

GuardEnabled_StopActive(expected_revision) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)

GuardEnabled_StopPaused(expected_revision) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)

GuardEnabled_ClassifyEligibilityActive ==
    /\ phase = "Active"

GuardEnabled_ClassifyEligibilityPausedElapsed(now_utc_ms) ==
    /\ phase = "Paused"
    /\ ((paused_until_utc_ms # None) /\ ((IF "value" \in DOMAIN paused_until_utc_ms THEN paused_until_utc_ms["value"] ELSE None) <= now_utc_ms))

GuardEnabled_ClassifyEligibilityPausedPending(now_utc_ms) ==
    /\ phase = "Paused"
    /\ (IF (paused_until_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN paused_until_utc_ms THEN paused_until_utc_ms["value"] ELSE None) > now_utc_ms))

GuardEnabled_ClassifyEligibilitySuperseded ==
    /\ phase = "Superseded"

GuardEnabled_ClassifyEligibilityStopped ==
    /\ phase = "Stopped"

GuardEnabled_ClassifyAuthorityActive ==
    /\ phase = "Active"

GuardEnabled_ClassifyAuthorityPaused ==
    /\ phase = "Paused"

GuardEnabled_ClassifyAuthoritySuperseded ==
    /\ phase = "Superseded"

GuardEnabled_ClassifyAuthorityStopped ==
    /\ phase = "Stopped"

GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = FALSE)

GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = FALSE)

GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (weighing_record = "NoRecord")

GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (weighing_record # "NoRecord")
    /\ (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (IF (record_names_binding = FALSE) THEN TRUE ELSE (item_revision < weighed_item_revision)))

GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "Unresolved")

GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record # "NoRecord")
    /\ (weighing_record # "Unresolved")
    /\ (attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) = FALSE)

GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "NeverWeighed")
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)

GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "Started")
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighed_item_revision < item_revision)

GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "Started")
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighed_item_revision >= item_revision)

GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_ClassifyWeighingNotActivePaused ==
    /\ phase = "Paused"

GuardEnabled_ClassifyWeighingNotActiveSuperseded ==
    /\ phase = "Superseded"

GuardEnabled_ClassifyWeighingNotActiveStopped ==
    /\ phase = "Stopped"

GuardEnabled_ObserveContinuityCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Active"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ attention_store_level(ledger_store_seen, store_sequence)

GuardEnabled_ObserveContinuityCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Paused"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ attention_store_level(ledger_store_seen, store_sequence)

GuardEnabled_ObserveContinuityCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Superseded"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ attention_store_level(ledger_store_seen, store_sequence)

GuardEnabled_ObserveContinuityCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Stopped"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ attention_store_level(ledger_store_seen, store_sequence)

GuardEnabled_ObserveContinuityNotCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Active"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)

GuardEnabled_ObserveContinuityNotCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Paused"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)

GuardEnabled_ObserveContinuityNotCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Superseded"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)

GuardEnabled_ObserveContinuityNotCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Stopped"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)

GuardEnabled_ObserveContinuityStoreWrittenPastActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Active"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ (attention_store_level(ledger_store_seen, store_sequence) = FALSE)

GuardEnabled_ObserveContinuityStoreWrittenPastPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Paused"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ (attention_store_level(ledger_store_seen, store_sequence) = FALSE)

GuardEnabled_ObserveContinuityStoreWrittenPastSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Superseded"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ (attention_store_level(ledger_store_seen, store_sequence) = FALSE)

GuardEnabled_ObserveContinuityStoreWrittenPastStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Stopped"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ (attention_store_level(ledger_store_seen, store_sequence) = FALSE)

GuardEnabled_ClassifyAttemptOptedOut(turn_starts_enabled) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = FALSE)

GuardEnabled_ClassifyAttemptContinuityNotCarried(turn_starts_enabled, continuity_carried) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = FALSE)

GuardEnabled_ClassifyAttemptUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (IF (record_names_binding = FALSE) THEN TRUE ELSE (item_revision < weighed_item_revision)))

GuardEnabled_ClassifyAttemptNotTheStandingStart(attempt_starts, item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (IF (weighing_record # "Started") THEN TRUE ELSE (weighing_starts # attempt_starts))
    /\ (weighing_record # "EndedIncomplete")

GuardEnabled_ClassifyAttemptClaimLost(attempt_starts, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "Started")
    /\ (weighing_starts = attempt_starts)
    /\ (attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) = FALSE)

GuardEnabled_ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_ClassifyAttemptNotActivePaused ==
    /\ phase = "Paused"

GuardEnabled_ClassifyAttemptNotActiveSuperseded ==
    /\ phase = "Superseded"

GuardEnabled_ClassifyAttemptNotActiveStopped ==
    /\ phase = "Stopped"

GuardEnabled_InitializeWeighingAtCreation(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Active"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "BindingCreated")
    /\ (item_revision > 0)
    /\ (IF (creator # "AnotherThanTheTarget") THEN TRUE ELSE (mode # "Pursue"))
    /\ (IF (creator # "NotStated") THEN TRUE ELSE (attention_replaced_turn_owed(replaced_record, replaced_weighed_item_revision, item_revision) = FALSE))

GuardEnabled_InitializeWeighingOwed(origin, item_revision, creator, mode) ==
    /\ phase = "Active"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "BindingCreated")
    /\ (item_revision > 0)
    /\ (creator = "AnotherThanTheTarget")
    /\ (mode = "Pursue")

GuardEnabled_InitializeWeighingUnresolvedOverOwedWork(origin, item_revision, creator, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Active"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "BindingCreated")
    /\ (item_revision > 0)
    /\ (creator = "NotStated")
    /\ attention_replaced_turn_owed(replaced_record, replaced_weighed_item_revision, item_revision)

GuardEnabled_InitializeWeighingUnresolved(origin, item_revision) ==
    /\ phase = "Active"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)

GuardEnabled_InitializeWeighingUnresolvedNotActivePaused(origin, item_revision) ==
    /\ phase = "Paused"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)

GuardEnabled_InitializeWeighingUnresolvedNotActiveSuperseded(origin, item_revision) ==
    /\ phase = "Superseded"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)

GuardEnabled_InitializeWeighingUnresolvedNotActiveStopped(origin, item_revision) ==
    /\ phase = "Stopped"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)

GuardEnabled_ReconsiderReleasedDependency(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, continuity_carried, turn_starts_enabled, pursues, still_ready, latest_sequence, covered_sequence, started_sequence) ==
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

GuardEnabled_RestoreReleasedDependencyActive(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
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

GuardEnabled_RestoreReleasedDependencyPaused(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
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

GuardEnabled_RestoreReleasedDependencySuperseded(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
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

GuardEnabled_RestoreReleasedDependencyStopped(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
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

GuardEnabled_MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_WeighPursuerWriteBaselinedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Baselined")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ (marked_item_revision = 0)

GuardEnabled_WeighPursuerWriteBaselinedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Baselined")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ (marked_item_revision = 0)

GuardEnabled_WeighPursuerWriteWeighedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Weighed")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ (marked_item_revision = 0)

GuardEnabled_WeighPursuerWriteWeighedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Weighed")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ (marked_item_revision = 0)

GuardEnabled_BindClaimActive(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth) ==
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

GuardEnabled_TurnCompletedActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_WithdrawTurnStartActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts = 0)

GuardEnabled_WithdrawTurnStartPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts = 0)

GuardEnabled_WithdrawTurnStartSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts = 0)

GuardEnabled_WithdrawTurnStartStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts = 0)

GuardEnabled_ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_MarkAnothersWriteWhileStarted(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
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

GuardEnabled_MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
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

GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnStartAfterIncompleteEnd(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth) ==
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

GuardEnabled_ClassifyAttemptEndedIncomplete(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "EndedIncomplete")

GuardEnabled_ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_TurnCompletedKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_MarkAnothersWriteWhileTheMarkerStands(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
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

GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnStartWhileTheMarkerStands(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth) ==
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

GuardEnabled_WithdrawTurnStartRestoringTheMark(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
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

GuardEnabled_WithdrawTurnStartUnderTheMarker(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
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

GuardEnabled_WithdrawTurnStartUnderTheMarkerNotActivePaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_WithdrawTurnStartUnderTheMarkerNotActiveSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_WithdrawTurnStartUnderTheMarkerNotActiveStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnEndedNeverStagedRestoringTheMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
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

GuardEnabled_TurnEndedNeverStagedUnderTheMarker(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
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

GuardEnabled_TurnEndedIncompleteOverItsOwnMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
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

GuardEnabled_WeighPursuerWriteStartedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Started")
    /\ (written_item_revision <= item_revision)
    /\ (IF ((own_writes_through_item_revision = 0) /\ (written_item_revision = (weighed_item_revision + 1))) THEN TRUE ELSE ((own_writes_through_item_revision # 0) /\ (written_item_revision = (own_writes_through_item_revision + 1))))
    /\ (marked_item_revision <= weighed_item_revision)

GuardEnabled_WeighPursuerWriteStartedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Started")
    /\ (written_item_revision <= item_revision)
    /\ (IF ((own_writes_through_item_revision = 0) /\ (written_item_revision = (weighed_item_revision + 1))) THEN TRUE ELSE ((own_writes_through_item_revision # 0) /\ (written_item_revision = (own_writes_through_item_revision + 1))))
    /\ (marked_item_revision <= weighed_item_revision)

GuardEnabled_TurnCompletedOverItsOwnWritesActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedOverItsOwnWritesPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedOverItsOwnWritesSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedOverItsOwnWritesStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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

GuardEnabled_MarkAnothersWriteWhileStartedPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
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

GuardEnabled_MarkAnothersWriteAfterIncompleteEndPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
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

GuardEnabled_MarkAnothersWriteWhileTheMarkerStandsPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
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

Checked_PauseActive(expected_revision, until_utc_ms) ==
    /\ PauseActive(expected_revision, until_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_PausePaused(expected_revision, until_utc_ms) ==
    /\ PausePaused(expected_revision, until_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ResumePaused(expected_revision) ==
    /\ ResumePaused(expected_revision)
    /\ ambiguous_transition' = FALSE

Checked_SupersedeActive(expected_revision, arg_superseded_by_binding_key, at_utc_ms) ==
    /\ SupersedeActive(expected_revision, arg_superseded_by_binding_key, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_SupersedePaused(expected_revision, arg_superseded_by_binding_key, at_utc_ms) ==
    /\ SupersedePaused(expected_revision, arg_superseded_by_binding_key, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_StopActive(expected_revision, at_utc_ms) ==
    /\ StopActive(expected_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_StopPaused(expected_revision, at_utc_ms) ==
    /\ StopPaused(expected_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyEligibilityActive(now_utc_ms) ==
    /\ ClassifyEligibilityActive(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyEligibilityPausedElapsed(now_utc_ms) ==
    /\ GuardEnabled_ClassifyEligibilityPausedElapsed(now_utc_ms)
    /\ IF ((GuardEnabled_ClassifyEligibilityPausedPending(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyEligibilityPausedElapsed(now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyEligibilityPausedPending(now_utc_ms) ==
    /\ GuardEnabled_ClassifyEligibilityPausedPending(now_utc_ms)
    /\ IF ((GuardEnabled_ClassifyEligibilityPausedElapsed(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyEligibilityPausedPending(now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyEligibilitySuperseded(now_utc_ms) ==
    /\ ClassifyEligibilitySuperseded(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyEligibilityStopped(now_utc_ms) ==
    /\ ClassifyEligibilityStopped(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyAuthorityActive(mode, delegated_authority) ==
    /\ ClassifyAuthorityActive(mode, delegated_authority)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyAuthorityPaused(mode, delegated_authority) ==
    /\ ClassifyAuthorityPaused(mode, delegated_authority)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyAuthoritySuperseded(mode, delegated_authority) ==
    /\ ClassifyAuthoritySuperseded(mode, delegated_authority)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyAuthorityStopped(mode, delegated_authority) ==
    /\ ClassifyAuthorityStopped(mode, delegated_authority)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingOptedOut(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)
    /\ IF ((GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingOptedOut(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingContinuityNotCarried(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingContinuityNotCarried(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingNoRecord(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingNoRecord(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingUntrusted(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingUntrusted(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingUnresolved(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingUnresolved(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingNotActivePaused(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ ClassifyWeighingNotActivePaused(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingNotActiveSuperseded(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ ClassifyWeighingNotActiveSuperseded(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingNotActiveStopped(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ ClassifyWeighingNotActiveStopped(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    /\ IF ((GuardEnabled_ObserveContinuityNotCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)) \/ (GuardEnabled_ObserveContinuityStoreWrittenPastActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    /\ IF ((GuardEnabled_ObserveContinuityNotCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)) \/ (GuardEnabled_ObserveContinuityStoreWrittenPastPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    /\ IF ((GuardEnabled_ObserveContinuityNotCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)) \/ (GuardEnabled_ObserveContinuityStoreWrittenPastSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    /\ IF ((GuardEnabled_ObserveContinuityNotCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)) \/ (GuardEnabled_ObserveContinuityStoreWrittenPastStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityNotCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityNotCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ IF ((GuardEnabled_ObserveContinuityCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)) \/ (GuardEnabled_ObserveContinuityStoreWrittenPastActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityNotCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityNotCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityNotCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ IF ((GuardEnabled_ObserveContinuityCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)) \/ (GuardEnabled_ObserveContinuityStoreWrittenPastPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityNotCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityNotCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityNotCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ IF ((GuardEnabled_ObserveContinuityCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)) \/ (GuardEnabled_ObserveContinuityStoreWrittenPastSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityNotCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityNotCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityNotCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ IF ((GuardEnabled_ObserveContinuityCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)) \/ (GuardEnabled_ObserveContinuityStoreWrittenPastStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityNotCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityStoreWrittenPastActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityStoreWrittenPastActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    /\ IF ((GuardEnabled_ObserveContinuityCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)) \/ (GuardEnabled_ObserveContinuityNotCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityStoreWrittenPastActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityStoreWrittenPastPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityStoreWrittenPastPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    /\ IF ((GuardEnabled_ObserveContinuityCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)) \/ (GuardEnabled_ObserveContinuityNotCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityStoreWrittenPastPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityStoreWrittenPastSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityStoreWrittenPastSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    /\ IF ((GuardEnabled_ObserveContinuityCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)) \/ (GuardEnabled_ObserveContinuityNotCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityStoreWrittenPastSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveContinuityStoreWrittenPastStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ GuardEnabled_ObserveContinuityStoreWrittenPastStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    /\ IF ((GuardEnabled_ObserveContinuityCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)) \/ (GuardEnabled_ObserveContinuityNotCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveContinuityStoreWrittenPastStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptOptedOut(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyAttemptOptedOut(turn_starts_enabled)
    /\ IF ((GuardEnabled_ClassifyAttemptContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyAttemptUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptNotTheStandingStart(attempt_starts, item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptClaimLost(attempt_starts, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptEndedIncomplete(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAttemptOptedOut(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptContinuityNotCarried(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyAttemptContinuityNotCarried(turn_starts_enabled, continuity_carried)
    /\ IF ((GuardEnabled_ClassifyAttemptOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyAttemptUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptNotTheStandingStart(attempt_starts, item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptClaimLost(attempt_starts, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptEndedIncomplete(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAttemptContinuityNotCarried(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptUntrusted(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyAttemptUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyAttemptOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyAttemptContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyAttemptNotTheStandingStart(attempt_starts, item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptClaimLost(attempt_starts, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptEndedIncomplete(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAttemptUntrusted(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptNotTheStandingStart(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyAttemptNotTheStandingStart(attempt_starts, item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyAttemptOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyAttemptContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyAttemptUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptClaimLost(attempt_starts, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptEndedIncomplete(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAttemptNotTheStandingStart(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptClaimLost(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyAttemptClaimLost(attempt_starts, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyAttemptOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyAttemptContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyAttemptUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptNotTheStandingStart(attempt_starts, item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptEndedIncomplete(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAttemptClaimLost(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyAttemptOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyAttemptContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyAttemptUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptNotTheStandingStart(attempt_starts, item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptClaimLost(attempt_starts, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptEndedIncomplete(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyAttemptOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyAttemptContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyAttemptUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptNotTheStandingStart(attempt_starts, item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptClaimLost(attempt_starts, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptEndedIncomplete(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyAttemptOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyAttemptContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyAttemptUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptNotTheStandingStart(attempt_starts, item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptClaimLost(attempt_starts, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptEndedIncomplete(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptNotActivePaused(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ ClassifyAttemptNotActivePaused(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptNotActiveSuperseded(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ ClassifyAttemptNotActiveSuperseded(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptNotActiveStopped(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ ClassifyAttemptNotActiveStopped(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ ambiguous_transition' = FALSE

Checked_InitializeWeighingAtCreation(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ GuardEnabled_InitializeWeighingAtCreation(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    /\ IF ((GuardEnabled_InitializeWeighingOwed(origin, item_revision, creator, mode)) \/ (GuardEnabled_InitializeWeighingUnresolvedOverOwedWork(origin, item_revision, creator, replaced_record, replaced_weighed_item_revision)) \/ (GuardEnabled_InitializeWeighingUnresolved(origin, item_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ InitializeWeighingAtCreation(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
            /\ ambiguous_transition' = FALSE

Checked_InitializeWeighingOwed(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ GuardEnabled_InitializeWeighingOwed(origin, item_revision, creator, mode)
    /\ IF ((GuardEnabled_InitializeWeighingAtCreation(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)) \/ (GuardEnabled_InitializeWeighingUnresolvedOverOwedWork(origin, item_revision, creator, replaced_record, replaced_weighed_item_revision)) \/ (GuardEnabled_InitializeWeighingUnresolved(origin, item_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ InitializeWeighingOwed(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
            /\ ambiguous_transition' = FALSE

Checked_InitializeWeighingUnresolvedOverOwedWork(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ GuardEnabled_InitializeWeighingUnresolvedOverOwedWork(origin, item_revision, creator, replaced_record, replaced_weighed_item_revision)
    /\ IF ((GuardEnabled_InitializeWeighingAtCreation(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)) \/ (GuardEnabled_InitializeWeighingOwed(origin, item_revision, creator, mode)) \/ (GuardEnabled_InitializeWeighingUnresolved(origin, item_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ InitializeWeighingUnresolvedOverOwedWork(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
            /\ ambiguous_transition' = FALSE

Checked_InitializeWeighingUnresolved(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ GuardEnabled_InitializeWeighingUnresolved(origin, item_revision)
    /\ IF ((GuardEnabled_InitializeWeighingAtCreation(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)) \/ (GuardEnabled_InitializeWeighingOwed(origin, item_revision, creator, mode)) \/ (GuardEnabled_InitializeWeighingUnresolvedOverOwedWork(origin, item_revision, creator, replaced_record, replaced_weighed_item_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ InitializeWeighingUnresolved(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
            /\ ambiguous_transition' = FALSE

Checked_InitializeWeighingUnresolvedNotActivePaused(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ InitializeWeighingUnresolvedNotActivePaused(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    /\ ambiguous_transition' = FALSE

Checked_InitializeWeighingUnresolvedNotActiveSuperseded(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ InitializeWeighingUnresolvedNotActiveSuperseded(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    /\ ambiguous_transition' = FALSE

Checked_InitializeWeighingUnresolvedNotActiveStopped(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ InitializeWeighingUnresolvedNotActiveStopped(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    /\ ambiguous_transition' = FALSE

Checked_ReconsiderReleasedDependency(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, continuity_carried, turn_starts_enabled, pursues, still_ready, latest_sequence, covered_sequence, started_sequence) ==
    /\ ReconsiderReleasedDependency(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, continuity_carried, turn_starts_enabled, pursues, still_ready, latest_sequence, covered_sequence, started_sequence)
    /\ ambiguous_transition' = FALSE

Checked_RestoreReleasedDependencyActive(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
    /\ RestoreReleasedDependencyActive(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried)
    /\ ambiguous_transition' = FALSE

Checked_RestoreReleasedDependencyPaused(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
    /\ RestoreReleasedDependencyPaused(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried)
    /\ ambiguous_transition' = FALSE

Checked_RestoreReleasedDependencySuperseded(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
    /\ RestoreReleasedDependencySuperseded(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried)
    /\ ambiguous_transition' = FALSE

Checked_RestoreReleasedDependencyStopped(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
    /\ RestoreReleasedDependencyStopped(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried)
    /\ ambiguous_transition' = FALSE

Checked_MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ GuardEnabled_MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_MarkAnothersWriteWhileStarted(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)) \/ (GuardEnabled_MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)) \/ (GuardEnabled_MarkAnothersWriteWhileTheMarkerStands(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
            /\ ambiguous_transition' = FALSE

Checked_MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ GuardEnabled_MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_MarkAnothersWriteWhileStarted(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)) \/ (GuardEnabled_MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)) \/ (GuardEnabled_MarkAnothersWriteWhileTheMarkerStands(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
            /\ ambiguous_transition' = FALSE

Checked_WeighPursuerWriteBaselinedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_WeighPursuerWriteBaselinedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WeighPursuerWriteWeighedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_WeighPursuerWriteStartedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WeighPursuerWriteBaselinedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_WeighPursuerWriteBaselinedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_WeighPursuerWriteBaselinedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WeighPursuerWriteWeighedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_WeighPursuerWriteStartedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WeighPursuerWriteBaselinedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_WeighPursuerWriteWeighedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_WeighPursuerWriteWeighedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WeighPursuerWriteBaselinedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_WeighPursuerWriteStartedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WeighPursuerWriteWeighedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_WeighPursuerWriteWeighedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_WeighPursuerWriteWeighedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WeighPursuerWriteBaselinedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_WeighPursuerWriteStartedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WeighPursuerWriteWeighedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_BindClaimActive(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ BindClaimActive(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ ambiguous_transition' = FALSE

Checked_TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth) ==
    /\ GuardEnabled_TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)
    /\ IF ((GuardEnabled_TurnStartAfterIncompleteEnd(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)) \/ (GuardEnabled_TurnStartWhileTheMarkerStands(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawTurnStartActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_WithdrawTurnStartActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WithdrawTurnStartRestoringTheMark(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)) \/ (GuardEnabled_WithdrawTurnStartUnderTheMarker(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawTurnStartActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawTurnStartPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_WithdrawTurnStartPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WithdrawTurnStartUnderTheMarkerNotActivePaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawTurnStartPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawTurnStartSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_WithdrawTurnStartSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WithdrawTurnStartUnderTheMarkerNotActiveSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawTurnStartSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawTurnStartStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_WithdrawTurnStartStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WithdrawTurnStartUnderTheMarkerNotActiveStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawTurnStartStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnEndedNeverStagedRestoringTheMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)) \/ (GuardEnabled_TurnEndedNeverStagedUnderTheMarker(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)) \/ (GuardEnabled_TurnEndedIncompleteOverItsOwnMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnEndedNeverStagedRestoringTheMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)) \/ (GuardEnabled_TurnEndedNeverStagedUnderTheMarker(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)) \/ (GuardEnabled_TurnEndedIncompleteOverItsOwnMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_MarkAnothersWriteWhileStarted(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ GuardEnabled_MarkAnothersWriteWhileStarted(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
    /\ IF ((GuardEnabled_MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)) \/ (GuardEnabled_MarkAnothersWriteWhileTheMarkerStands(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkAnothersWriteWhileStarted(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
            /\ ambiguous_transition' = FALSE

Checked_MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ GuardEnabled_MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
    /\ IF ((GuardEnabled_MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_MarkAnothersWriteWhileStarted(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)) \/ (GuardEnabled_MarkAnothersWriteWhileTheMarkerStands(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnStartAfterIncompleteEnd(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth) ==
    /\ GuardEnabled_TurnStartAfterIncompleteEnd(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)
    /\ IF ((GuardEnabled_TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)) \/ (GuardEnabled_TurnStartWhileTheMarkerStands(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnStartAfterIncompleteEnd(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAttemptEndedIncomplete(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyAttemptEndedIncomplete(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyAttemptOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyAttemptContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyAttemptUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptNotTheStandingStart(attempt_starts, item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptClaimLost(attempt_starts, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAttemptEndedIncomplete(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_MarkAnothersWriteWhileTheMarkerStands(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ GuardEnabled_MarkAnothersWriteWhileTheMarkerStands(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
    /\ IF ((GuardEnabled_MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_MarkAnothersWriteWhileStarted(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)) \/ (GuardEnabled_MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkAnothersWriteWhileTheMarkerStands(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_ClassifyWeighingOptedOut(turn_starts_enabled)) \/ (GuardEnabled_ClassifyWeighingContinuityNotCarried(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingNoRecord(turn_starts_enabled, continuity_carried)) \/ (GuardEnabled_ClassifyWeighingUntrusted(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingUnresolved(item_revision, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnStartWhileTheMarkerStands(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth) ==
    /\ GuardEnabled_TurnStartWhileTheMarkerStands(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)
    /\ IF ((GuardEnabled_TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)) \/ (GuardEnabled_TurnStartAfterIncompleteEnd(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnStartWhileTheMarkerStands(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawTurnStartRestoringTheMark(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_WithdrawTurnStartRestoringTheMark(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ IF ((GuardEnabled_WithdrawTurnStartActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_WithdrawTurnStartUnderTheMarker(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawTurnStartRestoringTheMark(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawTurnStartUnderTheMarker(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_WithdrawTurnStartUnderTheMarker(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ IF ((GuardEnabled_WithdrawTurnStartActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_WithdrawTurnStartRestoringTheMark(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawTurnStartUnderTheMarker(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawTurnStartUnderTheMarkerNotActivePaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_WithdrawTurnStartUnderTheMarkerNotActivePaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WithdrawTurnStartPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawTurnStartUnderTheMarkerNotActivePaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawTurnStartUnderTheMarkerNotActiveSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_WithdrawTurnStartUnderTheMarkerNotActiveSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WithdrawTurnStartSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawTurnStartUnderTheMarkerNotActiveSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawTurnStartUnderTheMarkerNotActiveStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_WithdrawTurnStartUnderTheMarkerNotActiveStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WithdrawTurnStartStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawTurnStartUnderTheMarkerNotActiveStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_TurnEndedNeverStagedRestoringTheMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_TurnEndedNeverStagedRestoringTheMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ IF ((GuardEnabled_TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnEndedNeverStagedUnderTheMarker(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)) \/ (GuardEnabled_TurnEndedIncompleteOverItsOwnMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnEndedNeverStagedRestoringTheMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_TurnEndedNeverStagedUnderTheMarker(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_TurnEndedNeverStagedUnderTheMarker(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ IF ((GuardEnabled_TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnEndedNeverStagedRestoringTheMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)) \/ (GuardEnabled_TurnEndedIncompleteOverItsOwnMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnEndedNeverStagedUnderTheMarker(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_TurnEndedIncompleteOverItsOwnMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ GuardEnabled_TurnEndedIncompleteOverItsOwnMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnEndedNeverStagedRestoringTheMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)) \/ (GuardEnabled_TurnEndedNeverStagedUnderTheMarker(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnEndedIncompleteOverItsOwnMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ GuardEnabled_AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
    /\ IF ((GuardEnabled_ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)) \/ (GuardEnabled_AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
            /\ ambiguous_transition' = FALSE

Checked_WeighPursuerWriteStartedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_WeighPursuerWriteStartedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WeighPursuerWriteBaselinedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_WeighPursuerWriteWeighedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WeighPursuerWriteStartedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_WeighPursuerWriteStartedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_WeighPursuerWriteStartedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_WeighPursuerWriteBaselinedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_WeighPursuerWriteWeighedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WeighPursuerWriteStartedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedOverItsOwnWritesActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedOverItsOwnWritesActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedOverItsOwnWritesActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedOverItsOwnWritesPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedOverItsOwnWritesPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedOverItsOwnWritesPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedOverItsOwnWritesSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedOverItsOwnWritesSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedOverItsOwnWritesSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedOverItsOwnWritesStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedOverItsOwnWritesStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedOverItsOwnWritesStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ GuardEnabled_TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    /\ IF ((GuardEnabled_TurnCompletedStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)) \/ (GuardEnabled_TurnCompletedOverItsOwnWritesStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
            /\ ambiguous_transition' = FALSE

Checked_MarkAnothersWriteWhileStartedPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ GuardEnabled_MarkAnothersWriteWhileStartedPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
    /\ IF ((GuardEnabled_MarkAnothersWriteAfterIncompleteEndPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)) \/ (GuardEnabled_MarkAnothersWriteWhileTheMarkerStandsPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkAnothersWriteWhileStartedPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
            /\ ambiguous_transition' = FALSE

Checked_MarkAnothersWriteAfterIncompleteEndPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ GuardEnabled_MarkAnothersWriteAfterIncompleteEndPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
    /\ IF ((GuardEnabled_MarkAnothersWriteWhileStartedPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)) \/ (GuardEnabled_MarkAnothersWriteWhileTheMarkerStandsPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkAnothersWriteAfterIncompleteEndPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
            /\ ambiguous_transition' = FALSE

Checked_MarkAnothersWriteWhileTheMarkerStandsPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ GuardEnabled_MarkAnothersWriteWhileTheMarkerStandsPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
    /\ IF ((GuardEnabled_MarkAnothersWriteWhileStartedPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)) \/ (GuardEnabled_MarkAnothersWriteAfterIncompleteEndPaused(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkAnothersWriteWhileTheMarkerStandsPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
            /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E until_utc_ms \in OptionU64Values : Checked_PauseActive(expected_revision, until_utc_ms)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E until_utc_ms \in OptionU64Values : Checked_PausePaused(expected_revision, until_utc_ms)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : Checked_ResumePaused(expected_revision)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E arg_superseded_by_binding_key \in WorkAttentionBindingKeyValues : \E at_utc_ms \in 0..2 : Checked_SupersedeActive(expected_revision, arg_superseded_by_binding_key, at_utc_ms)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E arg_superseded_by_binding_key \in WorkAttentionBindingKeyValues : \E at_utc_ms \in 0..2 : Checked_SupersedePaused(expected_revision, arg_superseded_by_binding_key, at_utc_ms)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : Checked_StopActive(expected_revision, at_utc_ms)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : Checked_StopPaused(expected_revision, at_utc_ms)
    \/ (phase = "Active") /\ \E now_utc_ms \in 0..2 : Checked_ClassifyEligibilityActive(now_utc_ms)
    \/ (phase = "Paused") /\ \E now_utc_ms \in 0..2 : Checked_ClassifyEligibilityPausedElapsed(now_utc_ms)
    \/ (phase = "Paused") /\ \E now_utc_ms \in 0..2 : Checked_ClassifyEligibilityPausedPending(now_utc_ms)
    \/ (phase = "Superseded") /\ \E now_utc_ms \in 0..2 : Checked_ClassifyEligibilitySuperseded(now_utc_ms)
    \/ (phase = "Stopped") /\ \E now_utc_ms \in 0..2 : Checked_ClassifyEligibilityStopped(now_utc_ms)
    \/ (phase = "Active") /\ \E mode \in WorkAttentionModeValues : \E delegated_authority \in AttentionDelegatedAuthorityValues : Checked_ClassifyAuthorityActive(mode, delegated_authority)
    \/ (phase = "Paused") /\ \E mode \in WorkAttentionModeValues : \E delegated_authority \in AttentionDelegatedAuthorityValues : Checked_ClassifyAuthorityPaused(mode, delegated_authority)
    \/ (phase = "Superseded") /\ \E mode \in WorkAttentionModeValues : \E delegated_authority \in AttentionDelegatedAuthorityValues : Checked_ClassifyAuthoritySuperseded(mode, delegated_authority)
    \/ (phase = "Stopped") /\ \E mode \in WorkAttentionModeValues : \E delegated_authority \in AttentionDelegatedAuthorityValues : Checked_ClassifyAuthorityStopped(mode, delegated_authority)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyWeighingOptedOut(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, FALSE, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyWeighingContinuityNotCarried(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, FALSE, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyWeighingNoRecord(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyWeighingUntrusted(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingUnresolved(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyWeighingNotActivePaused(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyWeighingNotActiveSuperseded(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyWeighingNotActiveStopped(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Paused") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Superseded") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Stopped") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Active") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityNotCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Paused") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityNotCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Superseded") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityNotCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Stopped") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityNotCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Active") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityStoreWrittenPastActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Paused") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityStoreWrittenPastPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Superseded") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityStoreWrittenPastSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Stopped") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : Checked_ObserveContinuityStoreWrittenPastStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyAttemptOptedOut(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, FALSE, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyAttemptContinuityNotCarried(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, FALSE, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyAttemptUntrusted(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyAttemptNotTheStandingStart(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyAttemptClaimLost(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyAttemptAnotherTarget(attempt_starts, FALSE, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyAttemptDoNotResubmit(attempt_starts, TRUE, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyAttemptHandOverAgain(attempt_starts, TRUE, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyAttemptNotActivePaused(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Superseded") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyAttemptNotActiveSuperseded(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Stopped") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : Checked_ClassifyAttemptNotActiveStopped(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : Checked_InitializeWeighingAtCreation(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Active") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : Checked_InitializeWeighingOwed(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Active") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : Checked_InitializeWeighingUnresolvedOverOwedWork(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Active") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : Checked_InitializeWeighingUnresolved(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Paused") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : Checked_InitializeWeighingUnresolvedNotActivePaused(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Superseded") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : Checked_InitializeWeighingUnresolvedNotActiveSuperseded(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Stopped") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : Checked_InitializeWeighingUnresolvedNotActiveStopped(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E latest_sequence \in 0..2 : \E covered_sequence \in 0..2 : \E started_sequence \in 0..2 : Checked_ReconsiderReleasedDependency(expected_revision, item_revision, record_epoch, ledger_epoch, TRUE, TRUE, TRUE, TRUE, TRUE, latest_sequence, covered_sequence, started_sequence)
    \/ (phase = "Active") /\ \E started_revision \in 0..2 : \E recorded_own_revision \in 0..2 : \E observed_item_revision \in 0..2 : \E starts \in 0..2 : \E prior \in AttentionWeighingRecordValues : \E captured_sequence \in 0..2 : \E covered_sequence \in 0..2 : \E latest_sequence \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_RestoreReleasedDependencyActive(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E started_revision \in 0..2 : \E recorded_own_revision \in 0..2 : \E observed_item_revision \in 0..2 : \E starts \in 0..2 : \E prior \in AttentionWeighingRecordValues : \E captured_sequence \in 0..2 : \E covered_sequence \in 0..2 : \E latest_sequence \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_RestoreReleasedDependencyPaused(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E started_revision \in 0..2 : \E recorded_own_revision \in 0..2 : \E observed_item_revision \in 0..2 : \E starts \in 0..2 : \E prior \in AttentionWeighingRecordValues : \E captured_sequence \in 0..2 : \E covered_sequence \in 0..2 : \E latest_sequence \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_RestoreReleasedDependencySuperseded(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E started_revision \in 0..2 : \E recorded_own_revision \in 0..2 : \E observed_item_revision \in 0..2 : \E starts \in 0..2 : \E prior \in AttentionWeighingRecordValues : \E captured_sequence \in 0..2 : \E covered_sequence \in 0..2 : \E latest_sequence \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_RestoreReleasedDependencyStopped(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : \E writer_is_the_bindings_target \in BOOLEAN : Checked_MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, writer_is_the_bindings_target)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : \E writer_is_the_bindings_target \in BOOLEAN : Checked_MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, writer_is_the_bindings_target)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_WeighPursuerWriteBaselinedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_WeighPursuerWriteBaselinedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_WeighPursuerWriteWeighedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_WeighPursuerWriteWeighedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_BindClaimActive(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E projected_item_revision \in 0..2 : \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E exchange_depth \in 0..2 : Checked_TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, exchange_depth)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_WithdrawTurnStartActive(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_WithdrawTurnStartPaused(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_WithdrawTurnStartSuperseded(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_WithdrawTurnStartStopped(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : Checked_MarkAnothersWriteWhileStarted(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : Checked_MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E projected_item_revision \in 0..2 : \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E exchange_depth \in 0..2 : Checked_TurnStartAfterIncompleteEnd(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, exchange_depth)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyAttemptEndedIncomplete(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : Checked_MarkAnothersWriteWhileTheMarkerStands(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E projected_item_revision \in 0..2 : \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E exchange_depth \in 0..2 : Checked_TurnStartWhileTheMarkerStands(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, exchange_depth)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_WithdrawTurnStartRestoringTheMark(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_WithdrawTurnStartUnderTheMarker(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_WithdrawTurnStartUnderTheMarkerNotActivePaused(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_WithdrawTurnStartUnderTheMarkerNotActiveSuperseded(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_WithdrawTurnStartUnderTheMarkerNotActiveStopped(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_TurnEndedNeverStagedRestoringTheMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_TurnEndedNeverStagedUnderTheMarker(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : Checked_TurnEndedIncompleteOverItsOwnMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_WeighPursuerWriteStartedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_WeighPursuerWriteStartedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedOverItsOwnWritesActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedOverItsOwnWritesPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedOverItsOwnWritesSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedOverItsOwnWritesStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : Checked_TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : Checked_MarkAnothersWriteWhileStartedPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : Checked_MarkAnothersWriteAfterIncompleteEndPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : Checked_MarkAnothersWriteWhileTheMarkerStandsPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
