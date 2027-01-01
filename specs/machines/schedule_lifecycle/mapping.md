# ScheduleLifecycleMachine Mapping Note

<!-- GENERATED_COVERAGE_START -->
## Generated Coverage
This section is generated from the Rust machine catalog. Do not edit it by hand.

### Machine
- `ScheduleLifecycleMachine`

### Code Anchors
- `schedule_lifecycle` (machine `ScheduleLifecycleMachine`): `crates/meerkat-schedule/src/lifecycle.rs` — Schedule::apply domain-facing lifecycle transition seam over create, revise, update planning config active or paused, planning window, pause, resume, delete, supersede pending occurrences, sync target snapshot for active or paused materialized session bindings, record spent for an active, paused, already ended or deleted schedule, expire for an active or paused schedule at or after its expiry, before it, with none, already ended or deleted, revision, and planning cursor rules. It authorizes retirement of an active or paused wait timer at the observed revision.

### Scenarios
- `schedule_pause_resume_delete` — schedule transitions through create, pause, resume, and delete while advancing revision
- `schedule_revision_and_planning` — active or paused schedules revise, update planning config active or paused, record planning windows, sync target snapshots for materialized session bindings, confirm superseded occurrences, supersede pending occurrences, maintain positive revision, and require occurrence progress for planning cursor
- `schedule_spent_end` — an active or paused schedule whose trigger can yield no further due time and whose occurrences are all terminal records its end as spent beside its phase, a schedule that has already ended or is deleted is left as it is, a revise or a delete clears the end, the reason and the time of an end are set together, and a deleted schedule is not ended
- `schedule_expiry_end` — an active or paused schedule whose expiry has passed records its end as expired beside its phase at a time at or after the expiry, a report before the expiry or for a schedule with no expiry changes nothing, a schedule that has already ended or is deleted is left as it is, and a create or a revise sets the expiry
- `schedule_overdue_choice` — a caller's choice of which overdue occurrences fire, each or the newest only, is set by its own input and refused when it names the newest only beside a misfire policy that does not catch up; a create fires each and a revise gives the choice up with the catch-up window
- `schedule_expiry_told` — a schedule that ended as expired records once that its host was told, at or after the end, and whatever clears the end clears the record

### Transitions
- `CreateSchedule`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_pause_resume_delete`
- `ReviseActive`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_revision_and_planning`
- `RevisePaused`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_revision_and_planning`
- `UpdatePlanningConfigActive`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_revision_and_planning`
- `UpdatePlanningConfigPaused`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_revision_and_planning`
- `RecordPlanningWindowActive`
  - anchors: (unclaimed)
  - scenarios: `schedule_revision_and_planning`
- `SyncTargetSnapshotActive`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_revision_and_planning`
- `SyncTargetSnapshotPaused`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_revision_and_planning`
- `PauseActiveOrPaused`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ResumeActiveOrPaused`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `PermitWaitTimerRetirementActive`
  - anchors: `schedule_lifecycle`
  - scenarios: (unclaimed)
- `PermitWaitTimerRetirementPaused`
  - anchors: `schedule_lifecycle`
  - scenarios: (unclaimed)
- `DeleteActive`
  - anchors: `schedule_lifecycle`
  - scenarios: (unclaimed)
- `DeletePaused`
  - anchors: `schedule_lifecycle`
  - scenarios: (unclaimed)
- `DeleteDeleted`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ConfirmOccurrencesSupersededActive`
  - anchors: (unclaimed)
  - scenarios: `schedule_revision_and_planning`
- `ConfirmOccurrencesSupersededPaused`
  - anchors: (unclaimed)
  - scenarios: `schedule_revision_and_planning`
- `ConfirmOccurrencesSupersededDeleted`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `PauseForTargetActive`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `PauseForTargetPaused`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `PauseForTargetDeleted`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ResumeForTargetPausedForTarget`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ResumeForTargetPausedByName`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ResumeForTargetActive`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ResumeForTargetDeleted`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `RecordSpentActive`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_spent_end`
- `RecordSpentPaused`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_spent_end`
- `RecordSpentActiveEnded`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_spent_end`
- `RecordSpentPausedEnded`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_spent_end`
- `RecordSpentDeleted`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_spent_end`
- `ExpireActive`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_end`
- `ExpirePaused`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_end`
- `ExpireActiveNoExpiry`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_end`
- `ExpirePausedNoExpiry`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_end`
- `ExpireActiveBeforeExpiry`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_end`
- `ExpirePausedBeforeExpiry`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_end`
- `ExpireActiveEnded`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_end`
- `ExpirePausedEnded`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_end`
- `ExpireDeleted`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_end`
- `SetExpiryActive`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_end`
- `SetExpiryPaused`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_end`
- `ChooseOverdueActive`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_overdue_choice`
- `ChooseOverduePaused`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_overdue_choice`
- `RecordExpiryToldActive`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_told`
- `RecordExpiryToldPaused`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_expiry_told`

### Effects
- `EmitScheduleNotice`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `SupersedePendingOccurrences`
  - anchors: `schedule_lifecycle`
  - scenarios: `schedule_revision_and_planning`
- `PlanningWindowRecorded`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)

### Invariants
- `revision_is_positive`
  - anchors: (unclaimed)
  - scenarios: `schedule_revision_and_planning`
- `deleted_has_no_planning_cursor`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `paused_for_target_only_while_paused`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `planning_cursor_requires_occurrence_progress`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ended_reason_and_time_are_set_together`
  - anchors: (unclaimed)
  - scenarios: `schedule_spent_end`
- `deleted_is_not_ended`
  - anchors: (unclaimed)
  - scenarios: `schedule_spent_end`
- `expired_only_at_or_after_its_expiry`
  - anchors: (unclaimed)
  - scenarios: `schedule_expiry_end`
- `expiry_told_only_after_expiry`
  - anchors: (unclaimed)
  - scenarios: `schedule_expiry_told`
- `latest_only_only_under_catch_up_within`
  - anchors: (unclaimed)
  - scenarios: `schedule_overdue_choice`


<!-- GENERATED_COVERAGE_END -->
