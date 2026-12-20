# WorkAttentionLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `2`
- Rust owner: `self` / `catalog::dsl::work_attention_lifecycle`

## State
- Phase enum: `Active | Paused | Superseded | Stopped`
- `revision`: `u64`
- `paused_until_utc_ms`: `Option<u64>`
- `superseded_by_binding_key`: `Option<WorkAttentionBindingKey>`
- `terminal_at_utc_ms`: `Option<u64>`
- `weighing_record`: `AttentionWeighingRecord`
- `weighed_item_revision`: `u64`
- `bound_claimed_at_utc_ms`: `u64`
- `weighing_starts`: `u64`
- `started_claimed_at_utc_ms`: `u64`
- `incomplete_end_starts`: `u64`
- `marked_item_revision`: `u64`
- `started_over_record`: `AttentionWeighingRecord`
- `started_over_item_revision`: `u64`
- `own_writes_through_item_revision`: `u64`

## Inputs
- `Pause`(expected_revision: u64, until_utc_ms: Option<u64>)
- `Resume`(expected_revision: u64)
- `Supersede`(expected_revision: u64, superseded_by_binding_key: WorkAttentionBindingKey, at_utc_ms: u64)
- `Stop`(expected_revision: u64, at_utc_ms: u64)
- `ClassifyAttentionEligibility`(now_utc_ms: u64)
- `ClassifyAttentionAuthority`(mode: WorkAttentionMode, delegated_authority: AttentionDelegatedAuthority)
- `ClassifyAttentionWeighing`(item_revision: u64, claimed_at_utc_ms: u64, lease_expires_at_utc_ms: u64, now_utc_ms: u64, claim_held_elsewhere: Bool, turn_starts_enabled: Bool, continuity_carried: Bool, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool)
- `ObserveDependencyReady`(expected_revision: u64, item_revision: u64, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool, continuity_carried: Bool, turn_starts_enabled: Bool, pursues: Bool, still_ready: Bool, latest_sequence: u64, covered_sequence: u64, started_sequence: u64)
- `RestoreUnadmittedDependency`(started_revision: u64, recorded_own_revision: u64, observed_item_revision: u64, starts: u64, prior: AttentionWeighingRecord, captured_sequence: u64, covered_sequence: u64, latest_sequence: u64, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool, continuity_carried: Bool)
- `MarkAttentionUnweighed`(expected_revision: u64, item_revision: u64, claimed_at_utc_ms: u64, lease_expires_at_utc_ms: u64, now_utc_ms: u64, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool, written_by: AttentionWriteAttribution, writer_is_the_bindings_target: Bool)
- `WeighAttentionPursuerWrite`(expected_revision: u64, item_revision: u64, written_item_revision: u64, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool)
- `BindAttentionClaim`(item_revision: u64, claimed_at_utc_ms: u64, lease_expires_at_utc_ms: u64, now_utc_ms: u64, continuity_carried: Bool, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool)
- `RecordAttentionTurnStart`(expected_revision: u64, projected_item_revision: u64, item_revision: u64, offered_starts: u64, claimed_at_utc_ms: u64, lease_expires_at_utc_ms: u64, now_utc_ms: u64, claim_held_elsewhere: Bool, turn_starts_enabled: Bool, continuity_carried: Bool, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool, exchange_depth: u64)
- `RecordAttentionTurnCompleted`(item_revision: u64, offered_starts: u64, observed_item_revision: u64, weighed_through_item_revision: u64, continuity_carried: Bool, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool)
- `InitializeAttentionWeighing`(origin: AttentionWeighingOrigin, item_revision: u64, creator: AttentionBindingCreator, mode: WorkAttentionMode, replaced_record: AttentionWeighingRecord, replaced_weighed_item_revision: u64)
- `WithdrawAttentionTurnStart`(item_revision: u64, offered_starts: u64, observed_item_revision: u64, continuity_carried: Bool, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool, claimed_at_utc_ms: u64, lease_expires_at_utc_ms: u64, now_utc_ms: u64, claim_held_elsewhere: Bool)
- `ReconcileAttentionWeighing`(expected_revision: u64, item_revision: u64, fenced_item_revision: u64, offered_starts: u64, grant: AttentionReconciliationGrant, scope: AttentionReconciliationScope, continuity_carried: Bool, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool, acknowledges_incomplete_end: Bool)
- `ClassifyAttentionAttempt`(attempt_starts: u64, handover_target_is_recorded: Bool, deduplication: AttentionHandoverDeduplication, item_revision: u64, claimed_at_utc_ms: u64, lease_expires_at_utc_ms: u64, now_utc_ms: u64, claim_held_elsewhere: Bool, turn_starts_enabled: Bool, continuity_carried: Bool, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool)
- `ObserveAttentionContinuity`(witness_names_ledger: Bool, witness_epoch: u64, ledger_epoch: u64, witness_starts: u64, ledger_starts: u64, witness_resolutions: u64, ledger_resolutions: u64, ledger_store_seen: Option<u64>, store_sequence: u64)
- `RecordAttentionTurnEnded`(item_revision: u64, offered_starts: u64, observed_item_revision: u64, terminal: AttentionRunTerminal, stage_attempts: u64, receipt_names_the_start: Bool, continuity_carried: Bool, record_epoch: u64, ledger_epoch: u64, record_names_binding: Bool, claimed_at_utc_ms: u64, lease_expires_at_utc_ms: u64, now_utc_ms: u64, claim_held_elsewhere: Bool)

## Signals

## Effects
- `AttentionPaused`(revision: u64)
- `AttentionResumed`(revision: u64)
- `AttentionSuperseded`(revision: u64)
- `AttentionStopped`(revision: u64)
- `AttentionEligibilityClassified`(eligible: Bool)
- `AttentionAuthorityClassified`(can_get: Bool, can_add_evidence: Bool, can_release: Bool, can_update: Bool, can_block: Bool, can_create: Bool, can_link: Bool, can_link_parent: Bool, can_link_related: Bool, can_link_derived_from: Bool, can_close_own_review_item: Bool, can_close_if_policy_allows: Bool)
- `AttentionWeighingClassified`(verdict: AttentionWeighingVerdict)
- `AttentionWeighingRecorded`(record: AttentionWeighingRecord, item_revision: u64)
- `AttentionClaimBound`(claimed_at_utc_ms: u64)
- `AttentionWeighingReconciled`(item_revision: u64, starts: u64)
- `AttentionAttemptClassified`(verdict: AttentionAttemptVerdict)
- `AttentionContinuityObserved`(carried: Bool, cause: AttentionContinuityCause)
- `AttentionAnothersWriteMarked`(item_revision: u64)
- `AttentionIncompleteEndAcknowledged`(starts: u64, kept_marked_item_revision: u64)
- `AttentionIncompleteEndAcknowledgmentDeferred`(outstanding_starts: u64)

## Helpers
- `attention_is_adversarial`(mode: WorkAttentionMode) -> `Bool`
- `attention_can_get`(mode: WorkAttentionMode) -> `Bool`
- `attention_can_add_evidence`(mode: WorkAttentionMode) -> `Bool`
- `attention_can_release`(mode: WorkAttentionMode) -> `Bool`
- `attention_can_update`(mode: WorkAttentionMode) -> `Bool`
- `attention_can_block`(mode: WorkAttentionMode) -> `Bool`
- `attention_can_create`(mode: WorkAttentionMode) -> `Bool`
- `attention_can_link`(mode: WorkAttentionMode) -> `Bool`
- `attention_can_link_parent`(mode: WorkAttentionMode) -> `Bool`
- `attention_can_link_related`(mode: WorkAttentionMode) -> `Bool`
- `attention_can_link_derived_from`(mode: WorkAttentionMode) -> `Bool`
- `attention_can_close_own_review_item`(mode: WorkAttentionMode, delegated_authority: AttentionDelegatedAuthority) -> `Bool`
- `attention_can_close_if_policy_allows`(mode: WorkAttentionMode, delegated_authority: AttentionDelegatedAuthority) -> `Bool`
- `attention_claim_live`(claimed_at_utc_ms: u64, lease_expires_at_utc_ms: u64, now_utc_ms: u64) -> `Bool`
- `attention_continuity_carried`(witness_names_ledger: Bool, witness_epoch: u64, ledger_epoch: u64, witness_starts: u64, ledger_starts: u64, witness_resolutions: u64, ledger_resolutions: u64) -> `Bool`
- `attention_store_level`(ledger_store_seen: Option<u64>, store_sequence: u64) -> `Bool`
- `attention_claim_not_lost`(bound_at_utc_ms: u64, claimed_at_utc_ms: u64, lease_expires_at_utc_ms: u64, now_utc_ms: u64, claim_held_elsewhere: Bool) -> `Bool`
- `attention_claim_stands`(bound_at_utc_ms: u64, claimed_at_utc_ms: u64, lease_expires_at_utc_ms: u64, now_utc_ms: u64, claim_held_elsewhere: Bool) -> `Bool`
- `attention_replaced_turn_owed`(replaced_record: AttentionWeighingRecord, replaced_weighed_item_revision: u64, item_revision: u64) -> `Bool`

## Invariants
- `live_has_no_terminal_time`
- `paused_has_pause_state`
- `superseded_records_successor`
- `unrecorded_carries_no_revision`
- `unrecorded_is_unbound`
- `no_start_counted_means_no_start_claim`
- `incomplete_end_names_a_counted_start`
- `ended_incomplete_carries_its_marker`
- `anothers_write_is_marked_only_past_a_start`
- `only_a_start_under_the_marker_remembers_what_it_was_made_over`
- `a_start_under_the_marker_remembers_what_it_was_made_over`
- `own_writes_are_recorded_only_past_a_standing_start`
- `anothers_mark_past_a_start_is_past_the_turns_own_writes`

## Transitions
### `PauseActive`
- From: `Active`
- On: `Pause`(expected_revision, until_utc_ms)
- Guards:
  - ``
- Emits: `AttentionPaused`
- To: `Paused`

### `PausePaused`
- From: `Paused`
- On: `Pause`(expected_revision, until_utc_ms)
- Guards:
  - ``
- Emits: `AttentionPaused`
- To: `Paused`

### `ResumePaused`
- From: `Paused`
- On: `Resume`(expected_revision)
- Guards:
  - ``
- Emits: `AttentionResumed`
- To: `Active`

### `SupersedeActive`
- From: `Active`
- On: `Supersede`(expected_revision, superseded_by_binding_key, at_utc_ms)
- Guards:
  - ``
- Emits: `AttentionSuperseded`
- To: `Superseded`

### `SupersedePaused`
- From: `Paused`
- On: `Supersede`(expected_revision, superseded_by_binding_key, at_utc_ms)
- Guards:
  - ``
- Emits: `AttentionSuperseded`
- To: `Superseded`

### `StopActive`
- From: `Active`
- On: `Stop`(expected_revision, at_utc_ms)
- Guards:
  - ``
- Emits: `AttentionStopped`
- To: `Stopped`

### `StopPaused`
- From: `Paused`
- On: `Stop`(expected_revision, at_utc_ms)
- Guards:
  - ``
- Emits: `AttentionStopped`
- To: `Stopped`

### `ClassifyEligibilityActive`
- From: `Active`
- On: `ClassifyAttentionEligibility`(now_utc_ms)
- Emits: `AttentionEligibilityClassified`
- To: `Active`

### `ClassifyEligibilityPausedElapsed`
- From: `Paused`
- On: `ClassifyAttentionEligibility`(now_utc_ms)
- Guards:
  - `deadline_elapsed`
- Emits: `AttentionEligibilityClassified`
- To: `Paused`

### `ClassifyEligibilityPausedPending`
- From: `Paused`
- On: `ClassifyAttentionEligibility`(now_utc_ms)
- Guards:
  - `deadline_not_elapsed`
- Emits: `AttentionEligibilityClassified`
- To: `Paused`

### `ClassifyEligibilitySuperseded`
- From: `Superseded`
- On: `ClassifyAttentionEligibility`(now_utc_ms)
- Emits: `AttentionEligibilityClassified`
- To: `Superseded`

### `ClassifyEligibilityStopped`
- From: `Stopped`
- On: `ClassifyAttentionEligibility`(now_utc_ms)
- Emits: `AttentionEligibilityClassified`
- To: `Stopped`

### `ClassifyAuthorityActive`
- From: `Active`
- On: `ClassifyAttentionAuthority`(mode, delegated_authority)
- Emits: `AttentionAuthorityClassified`
- To: `Active`

### `ClassifyAuthorityPaused`
- From: `Paused`
- On: `ClassifyAttentionAuthority`(mode, delegated_authority)
- Emits: `AttentionAuthorityClassified`
- To: `Paused`

### `ClassifyAuthoritySuperseded`
- From: `Superseded`
- On: `ClassifyAttentionAuthority`(mode, delegated_authority)
- Emits: `AttentionAuthorityClassified`
- To: `Superseded`

### `ClassifyAuthorityStopped`
- From: `Stopped`
- On: `ClassifyAttentionAuthority`(mode, delegated_authority)
- Emits: `AttentionAuthorityClassified`
- To: `Stopped`

### `ClassifyWeighingOptedOut`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_not_enabled`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingContinuityNotCarried`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_not_carried`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingNoRecord`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `no_record`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingUntrusted`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `has_record`
  - `record_not_trusted`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingUnresolved`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `unresolved`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingClaimLost`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `has_record`
  - `not_unresolved`
  - `claim_lost`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingClaimChanged`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `has_record`
  - `not_unresolved`
  - `no_start_outstanding`
  - `claim_not_lost`
  - `claim_live`
  - `bound_to_another_claim`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingNeverWeighed`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `never_weighed`
  - `claim_not_lost`
  - `claim_stands`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingStartedBehind`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `claim_not_lost`
  - `item_moved_since_the_start`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingStartedCurrent`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `claim_not_lost`
  - `started_at_the_item_revision`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingBehind`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `stands_at_a_revision`
  - `claim_not_lost`
  - `claim_stands`
  - `item_moved_since_the_weighing`
  - `no_incomplete_end_stands_unacknowledged`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingCurrent`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `stands_at_a_revision`
  - `claim_not_lost`
  - `claim_stands`
  - `weighed_at_the_item_revision`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingNotActivePaused`
- From: `Paused`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Emits: `AttentionWeighingClassified`
- To: `Paused`

### `ClassifyWeighingNotActiveSuperseded`
- From: `Superseded`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Emits: `AttentionWeighingClassified`
- To: `Superseded`

### `ClassifyWeighingNotActiveStopped`
- From: `Stopped`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Emits: `AttentionWeighingClassified`
- To: `Stopped`

### `ObserveContinuityCarriedActive`
- From: `Active`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_carried`
  - `store_level`
- Emits: `AttentionContinuityObserved`
- To: `Active`

### `ObserveContinuityCarriedPaused`
- From: `Paused`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_carried`
  - `store_level`
- Emits: `AttentionContinuityObserved`
- To: `Paused`

### `ObserveContinuityCarriedSuperseded`
- From: `Superseded`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_carried`
  - `store_level`
- Emits: `AttentionContinuityObserved`
- To: `Superseded`

### `ObserveContinuityCarriedStopped`
- From: `Stopped`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_carried`
  - `store_level`
- Emits: `AttentionContinuityObserved`
- To: `Stopped`

### `ObserveContinuityNotCarriedActive`
- From: `Active`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_not_carried`
- Emits: `AttentionContinuityObserved`
- To: `Active`

### `ObserveContinuityNotCarriedPaused`
- From: `Paused`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_not_carried`
- Emits: `AttentionContinuityObserved`
- To: `Paused`

### `ObserveContinuityNotCarriedSuperseded`
- From: `Superseded`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_not_carried`
- Emits: `AttentionContinuityObserved`
- To: `Superseded`

### `ObserveContinuityNotCarriedStopped`
- From: `Stopped`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_not_carried`
- Emits: `AttentionContinuityObserved`
- To: `Stopped`

### `ObserveContinuityStoreWrittenPastActive`
- From: `Active`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_carried`
  - `store_not_level`
- Emits: `AttentionContinuityObserved`
- To: `Active`

### `ObserveContinuityStoreWrittenPastPaused`
- From: `Paused`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_carried`
  - `store_not_level`
- Emits: `AttentionContinuityObserved`
- To: `Paused`

### `ObserveContinuityStoreWrittenPastSuperseded`
- From: `Superseded`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_carried`
  - `store_not_level`
- Emits: `AttentionContinuityObserved`
- To: `Superseded`

### `ObserveContinuityStoreWrittenPastStopped`
- From: `Stopped`
- On: `ObserveAttentionContinuity`(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
- Guards:
  - `continuity_carried`
  - `store_not_level`
- Emits: `AttentionContinuityObserved`
- To: `Stopped`

### `ClassifyAttemptOptedOut`
- From: `Active`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_not_enabled`
- Emits: `AttentionAttemptClassified`
- To: `Active`

### `ClassifyAttemptContinuityNotCarried`
- From: `Active`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_not_carried`
- Emits: `AttentionAttemptClassified`
- To: `Active`

### `ClassifyAttemptUntrusted`
- From: `Active`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_not_trusted`
- Emits: `AttentionAttemptClassified`
- To: `Active`

### `ClassifyAttemptNotTheStandingStart`
- From: `Active`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `not_started_at_the_attempts_count`
  - `no_incomplete_end_stands`
- Emits: `AttentionAttemptClassified`
- To: `Active`

### `ClassifyAttemptClaimLost`
- From: `Active`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `at_the_attempts_count`
  - `claim_lost`
- Emits: `AttentionAttemptClassified`
- To: `Active`

### `ClassifyAttemptAnotherTarget`
- From: `Active`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `at_the_attempts_count`
  - `claim_not_lost`
  - `another_target`
- Emits: `AttentionAttemptClassified`
- To: `Active`

### `ClassifyAttemptDoNotResubmit`
- From: `Active`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `at_the_attempts_count`
  - `claim_not_lost`
  - `the_recorded_target`
  - `no_deduplication_stated`
- Emits: `AttentionAttemptClassified`
- To: `Active`

### `ClassifyAttemptHandOverAgain`
- From: `Active`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `at_the_attempts_count`
  - `claim_not_lost`
  - `the_recorded_target`
  - `deduplication_stated`
- Emits: `AttentionAttemptClassified`
- To: `Active`

### `ClassifyAttemptNotActivePaused`
- From: `Paused`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Emits: `AttentionAttemptClassified`
- To: `Paused`

### `ClassifyAttemptNotActiveSuperseded`
- From: `Superseded`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Emits: `AttentionAttemptClassified`
- To: `Superseded`

### `ClassifyAttemptNotActiveStopped`
- From: `Stopped`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Emits: `AttentionAttemptClassified`
- To: `Stopped`

### `InitializeWeighingAtCreation`
- From: `Active`
- On: `InitializeAttentionWeighing`(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
- Guards:
  - `no_record`
  - `nothing_unresolved_before_it`
  - `baselines_a_real_revision`
  - `the_creation_owes_nothing`
  - `an_unstated_creation_replaces_no_owed_work`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `InitializeWeighingOwed`
- From: `Active`
- On: `InitializeAttentionWeighing`(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
- Guards:
  - `no_record`
  - `nothing_unresolved_before_it`
  - `owes_at_a_real_revision`
  - `made_by_another_than_its_target`
  - `pursues`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `InitializeWeighingUnresolvedOverOwedWork`
- From: `Active`
- On: `InitializeAttentionWeighing`(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
- Guards:
  - `no_record`
  - `nothing_unresolved_before_it`
  - `names_a_real_revision`
  - `the_creating_act_does_not_say_who_made_it`
  - `it_replaces_owed_work`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `InitializeWeighingUnresolved`
- From: `Active`
- On: `InitializeAttentionWeighing`(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
- Guards:
  - `no_record`
  - `an_earlier_start_is_unresolved`
  - `names_a_real_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `InitializeWeighingUnresolvedNotActivePaused`
- From: `Paused`
- On: `InitializeAttentionWeighing`(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
- Guards:
  - `no_record`
  - `an_earlier_start_is_unresolved`
  - `names_a_real_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Paused`

### `InitializeWeighingUnresolvedNotActiveSuperseded`
- From: `Superseded`
- On: `InitializeAttentionWeighing`(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
- Guards:
  - `no_record`
  - `an_earlier_start_is_unresolved`
  - `names_a_real_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Superseded`

### `InitializeWeighingUnresolvedNotActiveStopped`
- From: `Stopped`
- On: `InitializeAttentionWeighing`(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
- Guards:
  - `no_record`
  - `an_earlier_start_is_unresolved`
  - `names_a_real_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Stopped`

### `ReconsiderReleasedDependency`
- From: `Active`
- On: `ObserveDependencyReady`(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, continuity_carried, turn_starts_enabled, pursues, still_ready, latest_sequence, covered_sequence, started_sequence)
- Guards:
  - `revision_current`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `continuity_carried`
  - `turn_starts_enabled`
  - `pursuing`
  - `dependency_still_released`
  - `new_close`
  - `no_start_outstanding`
  - `settled_record`
  - `same_revision`
  - `no_unresolved_end`
  - `no_unweighed_write`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `RestoreReleasedDependencyActive`
- From: `Active`
- On: `RestoreUnadmittedDependency`(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `continuity_carried`
  - `after_withdrawal`
  - `same_attempt`
  - `settled_before_start`
  - `real_revision`
  - `not_ahead_of_item`
  - `own_writes_follow_start`
  - `own_writes_not_ahead_of_item`
  - `uncovered_at_start`
  - `captured_in_ledger`
  - `no_unresolved_end`
  - `no_unweighed_write`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `RestoreReleasedDependencyPaused`
- From: `Paused`
- On: `RestoreUnadmittedDependency`(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `continuity_carried`
  - `after_withdrawal`
  - `same_attempt`
  - `settled_before_start`
  - `real_revision`
  - `not_ahead_of_item`
  - `own_writes_follow_start`
  - `own_writes_not_ahead_of_item`
  - `uncovered_at_start`
  - `captured_in_ledger`
  - `no_unresolved_end`
  - `no_unweighed_write`
- Emits: `AttentionWeighingRecorded`
- To: `Paused`

### `RestoreReleasedDependencySuperseded`
- From: `Superseded`
- On: `RestoreUnadmittedDependency`(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `continuity_carried`
  - `after_withdrawal`
  - `same_attempt`
  - `settled_before_start`
  - `real_revision`
  - `not_ahead_of_item`
  - `own_writes_follow_start`
  - `own_writes_not_ahead_of_item`
  - `uncovered_at_start`
  - `captured_in_ledger`
  - `no_unresolved_end`
  - `no_unweighed_write`
- Emits: `AttentionWeighingRecorded`
- To: `Superseded`

### `RestoreReleasedDependencyStopped`
- From: `Stopped`
- On: `RestoreUnadmittedDependency`(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `continuity_carried`
  - `after_withdrawal`
  - `same_attempt`
  - `settled_before_start`
  - `real_revision`
  - `not_ahead_of_item`
  - `own_writes_follow_start`
  - `own_writes_not_ahead_of_item`
  - `uncovered_at_start`
  - `captured_in_ledger`
  - `no_unresolved_end`
  - `no_unweighed_write`
- Emits: `AttentionWeighingRecorded`
- To: `Stopped`

### `MarkUnweighedClaimed`
- From: `Active`
- On: `MarkAttentionUnweighed`(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `has_record`
  - `not_unresolved`
  - `claim_live`
  - `no_start_outstanding`
  - `no_incomplete_end_stands`
  - `reopens_nothing_at_an_unchanged_revision`
  - `no_incomplete_end_stands_unacknowledged`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `MarkUnweighedUnclaimed`
- From: `Active`
- On: `MarkAttentionUnweighed`(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `has_record`
  - `not_unresolved`
  - `claim_absent`
  - `no_start_outstanding`
  - `no_incomplete_end_stands`
  - `reopens_nothing_at_an_unchanged_revision`
  - `no_incomplete_end_stands_unacknowledged`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `WeighPursuerWriteBaselinedActive`
- From: `Active`
- On: `WeighAttentionPursuerWrite`(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `revision_current`
  - `baselined`
  - `the_write_is_not_past_the_item`
  - `the_chain_is_unbroken`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `WeighPursuerWriteBaselinedPaused`
- From: `Paused`
- On: `WeighAttentionPursuerWrite`(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `revision_current`
  - `baselined`
  - `the_write_is_not_past_the_item`
  - `the_chain_is_unbroken`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingRecorded`
- To: `Paused`

### `WeighPursuerWriteWeighedActive`
- From: `Active`
- On: `WeighAttentionPursuerWrite`(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `revision_current`
  - `weighed`
  - `the_write_is_not_past_the_item`
  - `the_chain_is_unbroken`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `WeighPursuerWriteWeighedPaused`
- From: `Paused`
- On: `WeighAttentionPursuerWrite`(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `revision_current`
  - `weighed`
  - `the_write_is_not_past_the_item`
  - `the_chain_is_unbroken`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingRecorded`
- To: `Paused`

### `BindClaimActive`
- From: `Active`
- On: `BindAttentionClaim`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `has_record`
  - `not_unresolved`
  - `no_start_outstanding`
  - `claim_live`
  - `bound_to_another_claim`
- Emits: `AttentionClaimBound`
- To: `Active`

### `TurnStartFirst`
- From: `Active`
- On: `RecordAttentionTurnStart`(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)
- Guards:
  - `exchange_within_limit`
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `weighs_the_current_item`
  - `weighs_a_real_revision`
  - `claim_stands`
  - `offer_is_current`
  - `is_owed`
  - `no_incomplete_end_stands_unacknowledged`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `TurnCompletedActive`
- From: `Active`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_no_write_of_the_turn`
  - `no_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `TurnCompletedPaused`
- From: `Paused`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_no_write_of_the_turn`
  - `no_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Paused`

### `TurnCompletedSuperseded`
- From: `Superseded`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_no_write_of_the_turn`
  - `no_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Superseded`

### `TurnCompletedStopped`
- From: `Stopped`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_no_write_of_the_turn`
  - `no_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Stopped`

### `WithdrawTurnStartActive`
- From: `Active`
- On: `WithdrawAttentionTurnStart`(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `withdraws_the_started_revision`
  - `withdraws_its_own_start`
  - `no_incomplete_end_stands_unacknowledged`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `WithdrawTurnStartPaused`
- From: `Paused`
- On: `WithdrawAttentionTurnStart`(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `withdraws_the_started_revision`
  - `withdraws_its_own_start`
  - `no_incomplete_end_stands_unacknowledged`
- Emits: `AttentionWeighingRecorded`
- To: `Paused`

### `WithdrawTurnStartSuperseded`
- From: `Superseded`
- On: `WithdrawAttentionTurnStart`(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `withdraws_the_started_revision`
  - `withdraws_its_own_start`
  - `no_incomplete_end_stands_unacknowledged`
- Emits: `AttentionWeighingRecorded`
- To: `Superseded`

### `WithdrawTurnStartStopped`
- From: `Stopped`
- On: `WithdrawAttentionTurnStart`(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `withdraws_the_started_revision`
  - `withdraws_its_own_start`
  - `no_incomplete_end_stands_unacknowledged`
- Emits: `AttentionWeighingRecorded`
- To: `Stopped`

### `ReconcileWeighingActive`
- From: `Active`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_names_this_binding`
  - `revision_current`
  - `has_record`
  - `attempt_unaccounted_for_or_record_not_carried`
  - `a_standing_start_is_named_singly`
  - `acknowledges_no_incomplete_end`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `names_the_record_attempt`
- Emits: `AttentionWeighingReconciled`
- To: `Active`

### `ReconcileWeighingPaused`
- From: `Paused`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_names_this_binding`
  - `revision_current`
  - `has_record`
  - `attempt_unaccounted_for_or_record_not_carried`
  - `a_standing_start_is_named_singly`
  - `acknowledges_no_incomplete_end`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `names_the_record_attempt`
- Emits: `AttentionWeighingReconciled`
- To: `Paused`

### `ReconcileWeighingSuperseded`
- From: `Superseded`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_names_this_binding`
  - `revision_current`
  - `has_record`
  - `attempt_unaccounted_for_or_record_not_carried`
  - `a_standing_start_is_named_singly`
  - `acknowledges_no_incomplete_end`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `names_the_record_attempt`
- Emits: `AttentionWeighingReconciled`
- To: `Superseded`

### `ReconcileWeighingStopped`
- From: `Stopped`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_names_this_binding`
  - `revision_current`
  - `has_record`
  - `attempt_unaccounted_for_or_record_not_carried`
  - `a_standing_start_is_named_singly`
  - `acknowledges_no_incomplete_end`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `names_the_record_attempt`
- Emits: `AttentionWeighingReconciled`
- To: `Stopped`

### `TurnEndedIncomplete`
- From: `Active`
- On: `RecordAttentionTurnEnded`(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `ends_the_started_revision`
  - `ends_its_own_start`
  - `the_receipt_names_the_start`
  - `ended_without_completing`
  - `a_request_was_staged`
  - `no_mark_the_start_was_made_for_stands`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `TurnEndedNeverStaged`
- From: `Active`
- On: `RecordAttentionTurnEnded`(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `ends_the_started_revision`
  - `ends_its_own_start`
  - `the_receipt_names_the_start`
  - `ended_without_completing`
  - `no_request_was_ever_staged`
  - `no_incomplete_end_stands_unacknowledged`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `MarkAnothersWriteWhileStarted`
- From: `Active`
- On: `MarkAttentionUnweighed`(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `started`
  - `the_write_is_positively_anothers`
  - `the_writer_is_not_the_bindings_target`
  - `the_write_is_past_the_started_revision`
  - `the_mark_is_never_lowered`
  - `the_write_is_past_the_turns_own_recorded_writes`
- Emits: `AttentionAnothersWriteMarked`
- To: `Active`

### `MarkAnothersWriteAfterIncompleteEnd`
- From: `Active`
- On: `MarkAttentionUnweighed`(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `ended_incomplete`
  - `the_write_is_positively_anothers`
  - `the_writer_is_not_the_bindings_target`
  - `the_write_is_past_the_started_revision`
  - `the_mark_is_never_lowered`
- Emits: `AttentionAnothersWriteMarked`
- To: `Active`

### `ClassifyWeighingEndedIncomplete`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `ended_incomplete`
  - `claim_not_lost`
  - `claim_stands`
  - `no_write_by_another_is_marked_past_the_start`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingOwedAfterIncompleteEnd`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `ended_incomplete`
  - `claim_not_lost`
  - `claim_stands`
  - `a_write_by_another_is_marked_past_the_start`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `TurnStartAfterIncompleteEnd`
- From: `Active`
- On: `RecordAttentionTurnStart`(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)
- Guards:
  - `exchange_within_limit`
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `weighs_the_current_item`
  - `weighs_a_real_revision`
  - `claim_stands`
  - `offer_is_current`
  - `ended_incomplete`
  - `a_write_by_another_is_marked_past_the_start`
  - `the_mark_is_not_ahead_of_the_item`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `ClassifyAttemptEndedIncomplete`
- From: `Active`
- On: `ClassifyAttentionAttempt`(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `ended_incomplete`
- Emits: `AttentionAttemptClassified`
- To: `Active`

### `ReconcileAcknowledgingIncompleteEndActive`
- From: `Active`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `ended_incomplete`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Active`

### `ReconcileAcknowledgingIncompleteEndPaused`
- From: `Paused`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `ended_incomplete`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Paused`

### `ReconcileAcknowledgingIncompleteEndSuperseded`
- From: `Superseded`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `ended_incomplete`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Superseded`

### `ReconcileAcknowledgingIncompleteEndStopped`
- From: `Stopped`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `ended_incomplete`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Stopped`

### `AcknowledgeIncompleteEndActive`
- From: `Active`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `no_incomplete_end_stands`
  - `no_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Active`

### `AcknowledgeIncompleteEndPaused`
- From: `Paused`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `no_incomplete_end_stands`
  - `no_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Paused`

### `AcknowledgeIncompleteEndSuperseded`
- From: `Superseded`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `no_incomplete_end_stands`
  - `no_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Superseded`

### `AcknowledgeIncompleteEndStopped`
- From: `Stopped`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `no_incomplete_end_stands`
  - `no_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `no_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Stopped`

### `TurnCompletedKeepingAnothersMarkActive`
- From: `Active`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_no_write_of_the_turn`
  - `a_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `TurnCompletedKeepingAnothersMarkPaused`
- From: `Paused`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_no_write_of_the_turn`
  - `a_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Paused`

### `TurnCompletedKeepingAnothersMarkSuperseded`
- From: `Superseded`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_no_write_of_the_turn`
  - `a_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Superseded`

### `TurnCompletedKeepingAnothersMarkStopped`
- From: `Stopped`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_no_write_of_the_turn`
  - `a_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Stopped`

### `MarkAnothersWriteWhileTheMarkerStands`
- From: `Active`
- On: `MarkAttentionUnweighed`(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `stands_at_a_revision`
  - `an_incomplete_end_stands_unacknowledged`
  - `the_write_is_positively_anothers`
  - `the_writer_is_not_the_bindings_target`
  - `the_write_is_past_the_revision_the_record_stands_at`
  - `the_mark_is_never_lowered`
- Emits: `AttentionAnothersWriteMarked`
- To: `Active`

### `ClassifyWeighingClosedWhileTheMarkerStands`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `stands_at_a_revision`
  - `claim_not_lost`
  - `claim_stands`
  - `item_moved_since_the_weighing`
  - `an_incomplete_end_stands_unacknowledged`
  - `no_write_by_another_is_marked_past_the_record`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `ClassifyWeighingOwedWhileTheMarkerStands`
- From: `Active`
- On: `ClassifyAttentionWeighing`(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `stands_at_a_revision`
  - `claim_not_lost`
  - `claim_stands`
  - `item_moved_since_the_weighing`
  - `an_incomplete_end_stands_unacknowledged`
  - `a_write_by_another_is_marked_past_the_record`
- Emits: `AttentionWeighingClassified`
- To: `Active`

### `TurnStartWhileTheMarkerStands`
- From: `Active`
- On: `RecordAttentionTurnStart`(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth)
- Guards:
  - `exchange_within_limit`
  - `turn_starts_enabled`
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `weighs_the_current_item`
  - `weighs_a_real_revision`
  - `claim_stands`
  - `offer_is_current`
  - `stands_at_a_revision`
  - `an_incomplete_end_stands_unacknowledged`
  - `a_write_by_another_is_marked_past_the_record`
  - `the_mark_is_not_ahead_of_the_item`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `WithdrawTurnStartRestoringTheMark`
- From: `Active`
- On: `WithdrawAttentionTurnStart`(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `withdraws_the_started_revision`
  - `withdraws_its_own_start`
  - `an_incomplete_end_stands_unacknowledged`
  - `the_start_was_made_under_the_marker`
  - `the_claim_the_start_was_made_under_stands`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `WithdrawTurnStartUnderTheMarker`
- From: `Active`
- On: `WithdrawAttentionTurnStart`(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `withdraws_the_started_revision`
  - `withdraws_its_own_start`
  - `an_incomplete_end_stands_unacknowledged`
  - `the_start_was_made_under_the_marker`
  - `the_claim_the_start_was_made_under_does_not_stand`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `WithdrawTurnStartUnderTheMarkerNotActivePaused`
- From: `Paused`
- On: `WithdrawAttentionTurnStart`(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `withdraws_the_started_revision`
  - `withdraws_its_own_start`
  - `an_incomplete_end_stands_unacknowledged`
  - `the_start_was_made_under_the_marker`
- Emits: `AttentionWeighingRecorded`
- To: `Paused`

### `WithdrawTurnStartUnderTheMarkerNotActiveSuperseded`
- From: `Superseded`
- On: `WithdrawAttentionTurnStart`(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `withdraws_the_started_revision`
  - `withdraws_its_own_start`
  - `an_incomplete_end_stands_unacknowledged`
  - `the_start_was_made_under_the_marker`
- Emits: `AttentionWeighingRecorded`
- To: `Superseded`

### `WithdrawTurnStartUnderTheMarkerNotActiveStopped`
- From: `Stopped`
- On: `WithdrawAttentionTurnStart`(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `withdraws_the_started_revision`
  - `withdraws_its_own_start`
  - `an_incomplete_end_stands_unacknowledged`
  - `the_start_was_made_under_the_marker`
- Emits: `AttentionWeighingRecorded`
- To: `Stopped`

### `TurnEndedNeverStagedRestoringTheMark`
- From: `Active`
- On: `RecordAttentionTurnEnded`(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `ends_the_started_revision`
  - `ends_its_own_start`
  - `the_receipt_names_the_start`
  - `ended_without_completing`
  - `no_request_was_ever_staged`
  - `an_incomplete_end_stands_unacknowledged`
  - `the_start_was_made_under_the_marker`
  - `the_claim_the_start_was_made_under_stands`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `TurnEndedNeverStagedUnderTheMarker`
- From: `Active`
- On: `RecordAttentionTurnEnded`(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `ends_the_started_revision`
  - `ends_its_own_start`
  - `the_receipt_names_the_start`
  - `ended_without_completing`
  - `no_request_was_ever_staged`
  - `an_incomplete_end_stands_unacknowledged`
  - `the_start_was_made_under_the_marker`
  - `the_claim_the_start_was_made_under_does_not_stand`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `TurnEndedIncompleteOverItsOwnMark`
- From: `Active`
- On: `RecordAttentionTurnEnded`(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `ends_the_started_revision`
  - `ends_its_own_start`
  - `the_receipt_names_the_start`
  - `ended_without_completing`
  - `a_request_was_staged`
  - `a_mark_stands`
  - `the_mark_is_the_one_the_start_was_made_for`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive`
- From: `Active`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `ended_incomplete`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `a_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Active`

### `ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused`
- From: `Paused`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `ended_incomplete`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `a_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Paused`

### `ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded`
- From: `Superseded`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `ended_incomplete`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `a_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Superseded`

### `ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped`
- From: `Stopped`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `ended_incomplete`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `a_write_by_another_is_marked`
- Emits: `AttentionWeighingReconciled`, `AttentionIncompleteEndAcknowledged`
- To: `Stopped`

### `AcknowledgeIncompleteEndKeepingAnothersMarkActive`
- From: `Active`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `no_incomplete_end_stands`
  - `no_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `a_write_by_another_is_marked`
- Emits: `AttentionIncompleteEndAcknowledged`
- To: `Active`

### `AcknowledgeIncompleteEndKeepingAnothersMarkPaused`
- From: `Paused`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `no_incomplete_end_stands`
  - `no_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `a_write_by_another_is_marked`
- Emits: `AttentionIncompleteEndAcknowledged`
- To: `Paused`

### `AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded`
- From: `Superseded`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `no_incomplete_end_stands`
  - `no_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `a_write_by_another_is_marked`
- Emits: `AttentionIncompleteEndAcknowledged`
- To: `Superseded`

### `AcknowledgeIncompleteEndKeepingAnothersMarkStopped`
- From: `Stopped`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `no_incomplete_end_stands`
  - `no_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
  - `a_write_by_another_is_marked`
- Emits: `AttentionIncompleteEndAcknowledged`
- To: `Stopped`

### `AcknowledgeIncompleteEndAwaitsTheLaterStartActive`
- From: `Active`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `a_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
- Emits: `AttentionIncompleteEndAcknowledgmentDeferred`
- To: `Active`

### `AcknowledgeIncompleteEndAwaitsTheLaterStartPaused`
- From: `Paused`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `a_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
- Emits: `AttentionIncompleteEndAcknowledgmentDeferred`
- To: `Paused`

### `AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded`
- From: `Superseded`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `a_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
- Emits: `AttentionIncompleteEndAcknowledgmentDeferred`
- To: `Superseded`

### `AcknowledgeIncompleteEndAwaitsTheLaterStartStopped`
- From: `Stopped`
- On: `ReconcileAttentionWeighing`(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `a_later_start_is_outstanding`
  - `acknowledges_the_incomplete_end`
  - `the_record_is_named`
  - `granted`
  - `fence_is_the_item_revision`
  - `reconciles_a_real_revision`
  - `an_incomplete_end_is_on_record`
  - `names_the_start_that_ended_incomplete`
- Emits: `AttentionIncompleteEndAcknowledgmentDeferred`
- To: `Stopped`

### `WeighPursuerWriteStartedActive`
- From: `Active`
- On: `WeighAttentionPursuerWrite`(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `revision_current`
  - `started`
  - `the_write_is_not_past_the_item`
  - `the_chain_from_the_started_revision_is_unbroken`
  - `no_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `WeighPursuerWriteStartedPaused`
- From: `Paused`
- On: `WeighAttentionPursuerWrite`(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `revision_current`
  - `started`
  - `the_write_is_not_past_the_item`
  - `the_chain_from_the_started_revision_is_unbroken`
  - `no_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Paused`

### `TurnCompletedOverItsOwnWritesActive`
- From: `Active`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_writes_of_the_turn`
  - `the_recorded_writes_are_not_ahead_of_the_item`
  - `no_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `TurnCompletedOverItsOwnWritesPaused`
- From: `Paused`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_writes_of_the_turn`
  - `the_recorded_writes_are_not_ahead_of_the_item`
  - `no_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Paused`

### `TurnCompletedOverItsOwnWritesSuperseded`
- From: `Superseded`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_writes_of_the_turn`
  - `the_recorded_writes_are_not_ahead_of_the_item`
  - `no_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Superseded`

### `TurnCompletedOverItsOwnWritesStopped`
- From: `Stopped`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_writes_of_the_turn`
  - `the_recorded_writes_are_not_ahead_of_the_item`
  - `no_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Stopped`

### `TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive`
- From: `Active`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_writes_of_the_turn`
  - `the_recorded_writes_are_not_ahead_of_the_item`
  - `a_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Active`

### `TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused`
- From: `Paused`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_writes_of_the_turn`
  - `the_recorded_writes_are_not_ahead_of_the_item`
  - `a_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Paused`

### `TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded`
- From: `Superseded`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_writes_of_the_turn`
  - `the_recorded_writes_are_not_ahead_of_the_item`
  - `a_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Superseded`

### `TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped`
- From: `Stopped`
- On: `RecordAttentionTurnCompleted`(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
- Guards:
  - `continuity_carried`
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `started`
  - `completes_the_started_revision`
  - `completes_its_own_start`
  - `the_store_recorded_writes_of_the_turn`
  - `the_recorded_writes_are_not_ahead_of_the_item`
  - `a_write_by_another_is_marked_past_the_started_revision`
- Emits: `AttentionWeighingRecorded`
- To: `Stopped`

### `MarkAnothersWriteWhileStartedPaused`
- From: `Paused`
- On: `MarkAttentionUnweighed`(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `started`
  - `the_write_is_positively_anothers`
  - `the_writer_is_not_the_bindings_target`
  - `the_write_is_past_the_started_revision`
  - `the_mark_is_never_lowered`
  - `the_write_is_past_the_turns_own_recorded_writes`
- Emits: `AttentionAnothersWriteMarked`
- To: `Paused`

### `MarkAnothersWriteAfterIncompleteEndPaused`
- From: `Paused`
- On: `MarkAttentionUnweighed`(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `ended_incomplete`
  - `the_write_is_positively_anothers`
  - `the_writer_is_not_the_bindings_target`
  - `the_write_is_past_the_started_revision`
  - `the_mark_is_never_lowered`
- Emits: `AttentionAnothersWriteMarked`
- To: `Paused`

### `MarkAnothersWriteWhileTheMarkerStandsPaused`
- From: `Paused`
- On: `MarkAttentionUnweighed`(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target)
- Guards:
  - `record_epoch_current`
  - `record_names_this_binding`
  - `record_not_ahead_of_the_item`
  - `revision_current`
  - `stands_at_a_revision`
  - `an_incomplete_end_stands_unacknowledged`
  - `the_write_is_positively_anothers`
  - `the_writer_is_not_the_bindings_target`
  - `the_write_is_past_the_revision_the_record_stands_at`
  - `the_mark_is_never_lowered`
- Emits: `AttentionAnothersWriteMarked`
- To: `Paused`

## Coverage
### Code Anchors
- `work_attention_lifecycle` (machine `WorkAttentionLifecycleMachine`): `crates/meerkat-workgraph/src/machine.rs` — WorkAttentionMachine domain-facing lifecycle transition seam over Pause, Resume, Stop, and Supersede; effects AttentionPaused, AttentionResumed, AttentionStopped, AttentionSuperseded; invariants live_has_no_terminal_time, paused_has_pause_state, superseded_records_successor; Paused may have no deadline; revision, timed pause eligibility, stopped state, and supersession target ownership
- `work_attention_weighing` (machine `WorkAttentionLifecycleMachine`): `crates/meerkat-workgraph/src/store/attention_weighing.rs` — crate-private seam that hands the machine a binding's weighing record, the item's revision, the store's claim observation and the ledger's evidence, and mirrors the first record written with the binding, the verdict, the unweighed mark, the claim binding, the committed turn start and the turn completion; the memory store and the ledger of the durable store, with no caller yet

### Scenarios
- `work_attention_pause_resume_stop` — PauseActive, PausePaused, ResumePaused, SupersedeActive, SupersedePaused, StopActive, StopPaused, AttentionPaused, AttentionResumed, AttentionSuperseded, AttentionStopped, live_has_no_terminal_time, paused_has_pause_state, superseded_records_successor, timed pause eligibility, CAS revision, and terminal work item attention stop stay under WorkAttentionLifecycleMachine authority
- `work_attention_turn_start_decision` — whether an owed attention turn may start stays under WorkAttentionLifecycleMachine authority: a first record only from no record and only with its binding, exactly one weighing verdict per observation, nothing weighed on a record that is missing, untrusted or unresolved, a start only while the record's claim stands, once per offered count and only from Active, and a completion only of its own start at the revision that turn was started at
