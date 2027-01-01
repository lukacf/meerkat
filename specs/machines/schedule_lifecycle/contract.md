# ScheduleLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::schedule_lifecycle`

## State
- Phase enum: `Active | Paused | Deleted`
- `schedule_id`: `ScheduleId`
- `revision`: `u64`
- `trigger_key`: `TriggerKey`
- `target_binding_key`: `TargetBindingId`
- `misfire_policy`: `MisfirePolicy`
- `overlap_policy`: `OverlapPolicy`
- `missing_target_policy`: `MissingTargetPolicy`
- `planning_horizon_days`: `u64`
- `planning_horizon_occurrences`: `u64`
- `planning_cursor_utc_ms`: `Option<u64>`
- `next_occurrence_ordinal`: `u64`
- `superseded_ack_ids`: `Set<OccurrenceId>`
- `paused_for_target`: `Bool`
- `ended_reason`: `Option<ScheduleEndReason>`
- `ended_at_utc_ms`: `Option<u64>`
- `expires_at_utc_ms`: `Option<u64>`
- `overdue_latest_only`: `Bool`
- `expiry_told`: `Bool`

## Inputs
- `Create`(schedule_id: ScheduleId, trigger_key: TriggerKey, target_binding_key: TargetBindingId, misfire_policy: MisfirePolicy, overlap_policy: OverlapPolicy, missing_target_policy: MissingTargetPolicy, planning_horizon_days: Option<u64>, planning_horizon_occurrences: Option<u64>)
- `Revise`(trigger_key: TriggerKey, target_binding_key: TargetBindingId, misfire_policy: MisfirePolicy, overlap_policy: OverlapPolicy, missing_target_policy: MissingTargetPolicy, planning_horizon_days: u64, planning_horizon_occurrences: u64, at_utc_ms: u64)
- `UpdatePlanningConfig`(planning_horizon_days: u64, planning_horizon_occurrences: u64)
- `RecordPlanningWindow`(planning_cursor_utc_ms: u64, next_occurrence_ordinal: u64)
- `SyncTargetSnapshot`(target_binding_key: TargetBindingId)
- `Pause`(at_utc_ms: u64)
- `Resume`(at_utc_ms: u64)
- `Delete`(at_utc_ms: u64)
- `ConfirmOccurrencesSuperseded`(occurrence_id: OccurrenceId, superseding_revision: u64)
- `PauseForTarget`(at_utc_ms: u64)
- `ResumeForTarget`(at_utc_ms: u64)
- `RecordSpent`(at_utc_ms: u64)
- `Expire`(at_utc_ms: u64)
- `SetExpiry`(expires_at_utc_ms: Option<u64>)
- `ChooseOverdue`(latest_only: Bool)
- `RecordExpiryTold`(at_utc_ms: u64)
- `PermitWaitTimerRetirement`(settled: Bool, has_pending: Bool, has_claimed: Bool, has_dispatching: Bool, has_awaiting_completion: Bool, has_ended: Bool)

## Signals

## Effects
- `EmitScheduleNotice`(new_state: ScheduleLifecycleState, revision: u64)
- `SupersedePendingOccurrences`(superseding_revision: u64, at_utc_ms: u64)
- `PlanningWindowRecorded`(planning_cursor_utc_ms: u64, next_occurrence_ordinal: u64)

## Invariants
- `revision_is_positive`
- `deleted_has_no_planning_cursor`
- `paused_for_target_only_while_paused`
- `planning_cursor_requires_occurrence_progress`
- `ended_reason_and_time_are_set_together`
- `deleted_is_not_ended`
- `expired_only_at_or_after_its_expiry`
- `expiry_told_only_after_expiry`
- `latest_only_only_under_catch_up_within`

## Transitions
### `CreateSchedule`
- From: `Active`
- On: `Create`(schedule_id, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences)
- Emits: `EmitScheduleNotice`
- To: `Active`

### `ReviseActive`
- From: `Active`
- On: `Revise`(trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, at_utc_ms)
- Emits: `EmitScheduleNotice`, `SupersedePendingOccurrences`
- To: `Active`

### `RevisePaused`
- From: `Paused`
- On: `Revise`(trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, at_utc_ms)
- Emits: `EmitScheduleNotice`, `SupersedePendingOccurrences`
- To: `Paused`

### `UpdatePlanningConfigActive`
- From: `Active`
- On: `UpdatePlanningConfig`(planning_horizon_days, planning_horizon_occurrences)
- Emits: `EmitScheduleNotice`
- To: `Active`

### `UpdatePlanningConfigPaused`
- From: `Paused`
- On: `UpdatePlanningConfig`(planning_horizon_days, planning_horizon_occurrences)
- Emits: `EmitScheduleNotice`
- To: `Paused`

### `RecordPlanningWindowActive`
- From: `Active`
- On: `RecordPlanningWindow`(planning_cursor_utc_ms, next_occurrence_ordinal)
- Guards:
  - `planning_window_advances_ordinal`
  - `planning_cursor_advances`
- Emits: `EmitScheduleNotice`, `PlanningWindowRecorded`
- To: `Active`

### `SyncTargetSnapshotActive`
- From: `Active`
- On: `SyncTargetSnapshot`(target_binding_key)
- To: `Active`

### `SyncTargetSnapshotPaused`
- From: `Paused`
- On: `SyncTargetSnapshot`(target_binding_key)
- To: `Paused`

### `PauseActiveOrPaused`
- From: `Active`, `Paused`
- On: `Pause`(at_utc_ms)
- Emits: `EmitScheduleNotice`
- To: `Paused`

### `ResumeActiveOrPaused`
- From: `Active`, `Paused`
- On: `Resume`(at_utc_ms)
- Emits: `EmitScheduleNotice`
- To: `Active`

### `PermitWaitTimerRetirementActive`
- From: `Active`
- On: `PermitWaitTimerRetirement`(settled, has_pending, has_claimed, has_dispatching, has_awaiting_completion, has_ended)
- Guards:
  - `not_running`
  - `released_or_spent_orphan`
- To: `Active`

### `PermitWaitTimerRetirementPaused`
- From: `Paused`
- On: `PermitWaitTimerRetirement`(settled, has_pending, has_claimed, has_dispatching, has_awaiting_completion, has_ended)
- Guards:
  - `not_running`
  - `released_or_spent_orphan`
- To: `Paused`

### `DeleteActive`
- From: `Active`
- On: `Delete`(at_utc_ms)
- Emits: `EmitScheduleNotice`, `SupersedePendingOccurrences`
- To: `Deleted`

### `DeletePaused`
- From: `Paused`
- On: `Delete`(at_utc_ms)
- Emits: `EmitScheduleNotice`, `SupersedePendingOccurrences`
- To: `Deleted`

### `DeleteDeleted`
- From: `Deleted`
- On: `Delete`(at_utc_ms)
- To: `Deleted`

### `ConfirmOccurrencesSupersededActive`
- From: `Active`
- On: `ConfirmOccurrencesSuperseded`(occurrence_id, superseding_revision)
- To: `Active`

### `ConfirmOccurrencesSupersededPaused`
- From: `Paused`
- On: `ConfirmOccurrencesSuperseded`(occurrence_id, superseding_revision)
- To: `Paused`

### `ConfirmOccurrencesSupersededDeleted`
- From: `Deleted`
- On: `ConfirmOccurrencesSuperseded`(occurrence_id, superseding_revision)
- To: `Deleted`

### `PauseForTargetActive`
- From: `Active`
- On: `PauseForTarget`(at_utc_ms)
- Emits: `EmitScheduleNotice`
- To: `Paused`

### `PauseForTargetPaused`
- From: `Paused`
- On: `PauseForTarget`(at_utc_ms)
- To: `Paused`

### `PauseForTargetDeleted`
- From: `Deleted`
- On: `PauseForTarget`(at_utc_ms)
- To: `Deleted`

### `ResumeForTargetPausedForTarget`
- From: `Paused`
- On: `ResumeForTarget`(at_utc_ms)
- Guards:
  - ``
- Emits: `EmitScheduleNotice`
- To: `Active`

### `ResumeForTargetPausedByName`
- From: `Paused`
- On: `ResumeForTarget`(at_utc_ms)
- Guards:
  - ``
- To: `Paused`

### `ResumeForTargetActive`
- From: `Active`
- On: `ResumeForTarget`(at_utc_ms)
- To: `Active`

### `ResumeForTargetDeleted`
- From: `Deleted`
- On: `ResumeForTarget`(at_utc_ms)
- To: `Deleted`

### `RecordSpentActive`
- From: `Active`
- On: `RecordSpent`(at_utc_ms)
- Guards:
  - ``
- Emits: `EmitScheduleNotice`
- To: `Active`

### `RecordSpentPaused`
- From: `Paused`
- On: `RecordSpent`(at_utc_ms)
- Guards:
  - ``
- Emits: `EmitScheduleNotice`
- To: `Paused`

### `RecordSpentActiveEnded`
- From: `Active`
- On: `RecordSpent`(at_utc_ms)
- Guards:
  - ``
- To: `Active`

### `RecordSpentPausedEnded`
- From: `Paused`
- On: `RecordSpent`(at_utc_ms)
- Guards:
  - ``
- To: `Paused`

### `RecordSpentDeleted`
- From: `Deleted`
- On: `RecordSpent`(at_utc_ms)
- To: `Deleted`

### `ExpireActive`
- From: `Active`
- On: `Expire`(at_utc_ms)
- Guards:
  - ``
- Emits: `EmitScheduleNotice`
- To: `Active`

### `ExpirePaused`
- From: `Paused`
- On: `Expire`(at_utc_ms)
- Guards:
  - ``
- Emits: `EmitScheduleNotice`
- To: `Paused`

### `ExpireActiveNoExpiry`
- From: `Active`
- On: `Expire`(at_utc_ms)
- Guards:
  - ``
- To: `Active`

### `ExpirePausedNoExpiry`
- From: `Paused`
- On: `Expire`(at_utc_ms)
- Guards:
  - ``
- To: `Paused`

### `ExpireActiveBeforeExpiry`
- From: `Active`
- On: `Expire`(at_utc_ms)
- Guards:
  - ``
- To: `Active`

### `ExpirePausedBeforeExpiry`
- From: `Paused`
- On: `Expire`(at_utc_ms)
- Guards:
  - ``
- To: `Paused`

### `ExpireActiveEnded`
- From: `Active`
- On: `Expire`(at_utc_ms)
- Guards:
  - ``
- To: `Active`

### `ExpirePausedEnded`
- From: `Paused`
- On: `Expire`(at_utc_ms)
- Guards:
  - ``
- To: `Paused`

### `ExpireDeleted`
- From: `Deleted`
- On: `Expire`(at_utc_ms)
- To: `Deleted`

### `SetExpiryActive`
- From: `Active`
- On: `SetExpiry`(expires_at_utc_ms)
- Guards:
  - ``
- To: `Active`

### `SetExpiryPaused`
- From: `Paused`
- On: `SetExpiry`(expires_at_utc_ms)
- Guards:
  - ``
- To: `Paused`

### `ChooseOverdueActive`
- From: `Active`
- On: `ChooseOverdue`(latest_only)
- Guards:
  - ``
- To: `Active`

### `ChooseOverduePaused`
- From: `Paused`
- On: `ChooseOverdue`(latest_only)
- Guards:
  - ``
- To: `Paused`

### `RecordExpiryToldActive`
- From: `Active`
- On: `RecordExpiryTold`(at_utc_ms)
- Guards:
  - ``
- To: `Active`

### `RecordExpiryToldPaused`
- From: `Paused`
- On: `RecordExpiryTold`(at_utc_ms)
- Guards:
  - ``
- To: `Paused`

## Coverage
### Code Anchors
- `schedule_lifecycle` (machine `ScheduleLifecycleMachine`): `crates/meerkat-schedule/src/lifecycle.rs` — Schedule::apply domain-facing lifecycle transition seam over create, revise, update planning config active or paused, planning window, pause, resume, delete, supersede pending occurrences, sync target snapshot for active or paused materialized session bindings, record spent for an active, paused, already ended or deleted schedule, expire for an active or paused schedule at or after its expiry, before it, with none, already ended or deleted, revision, and planning cursor rules. It authorizes retirement of an active or paused wait timer at the observed revision.

### Scenarios
- `schedule_pause_resume_delete` — schedule transitions through create, pause, resume, and delete while advancing revision
- `schedule_revision_and_planning` — active or paused schedules revise, update planning config active or paused, record planning windows, sync target snapshots for materialized session bindings, confirm superseded occurrences, supersede pending occurrences, maintain positive revision, and require occurrence progress for planning cursor
- `schedule_spent_end` — an active or paused schedule whose trigger can yield no further due time and whose occurrences are all terminal records its end as spent beside its phase, a schedule that has already ended or is deleted is left as it is, a revise or a delete clears the end, the reason and the time of an end are set together, and a deleted schedule is not ended
- `schedule_expiry_end` — an active or paused schedule whose expiry has passed records its end as expired beside its phase at a time at or after the expiry, a report before the expiry or for a schedule with no expiry changes nothing, a schedule that has already ended or is deleted is left as it is, and a create or a revise sets the expiry
- `schedule_overdue_choice` — a caller's choice of which overdue occurrences fire, each or the newest only, is set by its own input and refused when it names the newest only beside a misfire policy that does not catch up; a create fires each and a revise gives the choice up with the catch-up window
- `schedule_expiry_told` — a schedule that ended as expired records once that its host was told, at or after the end, and whatever clears the end clears the record
