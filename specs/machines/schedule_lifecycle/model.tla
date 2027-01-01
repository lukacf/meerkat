---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for ScheduleLifecycleMachine.

CONSTANTS BooleanValues, MisfirePolicyValues, MissingTargetPolicyValues, NatValues, OccurrenceIdValues, OverlapPolicyValues, ScheduleEndReasonValues, ScheduleIdValues, ScheduleLifecycleStateValues, SetOfOccurrenceIdValues, TargetBindingIdValues, TriggerKeyValues

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

OptionScheduleEndReasonValues == {None} \cup {Some(x) : x \in ScheduleEndReasonValues}
OptionU64Values == {None} \cup {Some(x) : x \in NatValues}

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

VARIABLES phase, model_step_count, schedule_id, revision, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, planning_cursor_utc_ms, next_occurrence_ordinal, superseded_ack_ids, paused_for_target, ended_reason, ended_at_utc_ms, expires_at_utc_ms, overdue_latest_only, expiry_told

vars == << phase, model_step_count, schedule_id, revision, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, planning_cursor_utc_ms, next_occurrence_ordinal, superseded_ack_ids, paused_for_target, ended_reason, ended_at_utc_ms, expires_at_utc_ms, overdue_latest_only, expiry_told >>

Init ==
    /\ phase = "Active"
    /\ model_step_count = 0
    /\ schedule_id = "schedule-0"
    /\ revision = 1
    /\ trigger_key = "trigger-0"
    /\ target_binding_key = "target-0"
    /\ misfire_policy = "Skip"
    /\ overlap_policy = "SkipIfRunning"
    /\ missing_target_policy = "MarkMisfired"
    /\ planning_horizon_days = 30
    /\ planning_horizon_occurrences = 64
    /\ planning_cursor_utc_ms = None
    /\ next_occurrence_ordinal = 0
    /\ superseded_ack_ids = {}
    /\ paused_for_target = FALSE
    /\ ended_reason = None
    /\ ended_at_utc_ms = None
    /\ expires_at_utc_ms = None
    /\ overdue_latest_only = FALSE
    /\ expiry_told = FALSE

TerminalStutter ==
    /\ phase = "Deleted"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_1d0fb7057a943a7e == UNCHANGED << schedule_id, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, next_occurrence_ordinal, expires_at_utc_ms, overdue_latest_only >>
UnchangedFrame_1da2a8ba7648622f == UNCHANGED << schedule_id, revision, trigger_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, planning_cursor_utc_ms, next_occurrence_ordinal, superseded_ack_ids, paused_for_target, ended_reason, ended_at_utc_ms, expires_at_utc_ms, overdue_latest_only, expiry_told >>
UnchangedFrame_24cd56b359b2c1b6 == UNCHANGED << schedule_id, revision, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, planning_cursor_utc_ms, next_occurrence_ordinal, superseded_ack_ids, paused_for_target, ended_reason, ended_at_utc_ms, expires_at_utc_ms, overdue_latest_only, expiry_told >>
UnchangedFrame_2b0116a2df9d9e75 == UNCHANGED << schedule_id, revision, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, planning_cursor_utc_ms, next_occurrence_ordinal, superseded_ack_ids, paused_for_target, expires_at_utc_ms, overdue_latest_only, expiry_told >>
UnchangedFrame_40dac0de27bb7bd4 == UNCHANGED << schedule_id, next_occurrence_ordinal, expires_at_utc_ms >>
UnchangedFrame_66cc461f5f327005 == UNCHANGED << schedule_id, revision, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, planning_cursor_utc_ms, next_occurrence_ordinal, paused_for_target, ended_reason, ended_at_utc_ms, expires_at_utc_ms, overdue_latest_only, expiry_told >>
UnchangedFrame_7acd613b3e6fc3fb == UNCHANGED << schedule_id, revision, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, superseded_ack_ids, paused_for_target, ended_reason, ended_at_utc_ms, expires_at_utc_ms, overdue_latest_only, expiry_told >>
UnchangedFrame_b30be1988bdcaa5d == UNCHANGED << schedule_id, revision, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_cursor_utc_ms, next_occurrence_ordinal, superseded_ack_ids, paused_for_target, ended_reason, ended_at_utc_ms, expires_at_utc_ms, overdue_latest_only, expiry_told >>
UnchangedFrame_c9fc28df0b53aff2 == UNCHANGED << schedule_id, next_occurrence_ordinal, paused_for_target, expires_at_utc_ms >>
UnchangedFrame_cb6235597f56e923 == UNCHANGED << revision, planning_cursor_utc_ms, next_occurrence_ordinal, superseded_ack_ids, paused_for_target >>
UnchangedFrame_cd7f54c5e0317a30 == UNCHANGED << schedule_id, revision, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, planning_cursor_utc_ms, next_occurrence_ordinal, superseded_ack_ids, paused_for_target, ended_reason, ended_at_utc_ms, overdue_latest_only, expiry_told >>
UnchangedFrame_d156a1be33af5dd3 == UNCHANGED << schedule_id, revision, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, planning_cursor_utc_ms, next_occurrence_ordinal, superseded_ack_ids, paused_for_target, ended_reason, ended_at_utc_ms, expires_at_utc_ms, overdue_latest_only >>
UnchangedFrame_d25e3839b935aa93 == UNCHANGED << schedule_id, revision, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, planning_cursor_utc_ms, next_occurrence_ordinal, superseded_ack_ids, paused_for_target, ended_reason, ended_at_utc_ms, expires_at_utc_ms, expiry_told >>
UnchangedFrame_df75cbaca842c02a == UNCHANGED << schedule_id, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, next_occurrence_ordinal, paused_for_target, expires_at_utc_ms, overdue_latest_only >>
UnchangedFrame_eb2a28375cba4852 == UNCHANGED << schedule_id, revision, trigger_key, target_binding_key, misfire_policy, overlap_policy, missing_target_policy, planning_horizon_days, planning_horizon_occurrences, planning_cursor_utc_ms, next_occurrence_ordinal, superseded_ack_ids, ended_reason, ended_at_utc_ms, expires_at_utc_ms, overdue_latest_only, expiry_told >>

CreateSchedule(arg_schedule_id, arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ schedule_id' = arg_schedule_id
    /\ trigger_key' = arg_trigger_key
    /\ target_binding_key' = arg_target_binding_key
    /\ misfire_policy' = arg_misfire_policy
    /\ overlap_policy' = arg_overlap_policy
    /\ missing_target_policy' = arg_missing_target_policy
    /\ planning_horizon_days' = IF (arg_planning_horizon_days # None) THEN (IF "value" \in DOMAIN arg_planning_horizon_days THEN arg_planning_horizon_days["value"] ELSE None) ELSE planning_horizon_days
    /\ planning_horizon_occurrences' = IF (arg_planning_horizon_occurrences # None) THEN (IF "value" \in DOMAIN arg_planning_horizon_occurrences THEN arg_planning_horizon_occurrences["value"] ELSE None) ELSE planning_horizon_occurrences
    /\ ended_reason' = None
    /\ ended_at_utc_ms' = None
    /\ expires_at_utc_ms' = None
    /\ overdue_latest_only' = FALSE
    /\ expiry_told' = FALSE
    /\ UnchangedFrame_cb6235597f56e923


ReviseActive(arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences, at_utc_ms) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ trigger_key' = arg_trigger_key
    /\ target_binding_key' = arg_target_binding_key
    /\ misfire_policy' = arg_misfire_policy
    /\ overlap_policy' = arg_overlap_policy
    /\ missing_target_policy' = arg_missing_target_policy
    /\ planning_horizon_days' = arg_planning_horizon_days
    /\ planning_horizon_occurrences' = arg_planning_horizon_occurrences
    /\ planning_cursor_utc_ms' = None
    /\ superseded_ack_ids' = {}
    /\ ended_reason' = None
    /\ ended_at_utc_ms' = None
    /\ overdue_latest_only' = IF (arg_misfire_policy # "CatchUpWithin") THEN FALSE ELSE overdue_latest_only
    /\ expiry_told' = FALSE
    /\ UnchangedFrame_c9fc28df0b53aff2


RevisePaused(arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences, at_utc_ms) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ trigger_key' = arg_trigger_key
    /\ target_binding_key' = arg_target_binding_key
    /\ misfire_policy' = arg_misfire_policy
    /\ overlap_policy' = arg_overlap_policy
    /\ missing_target_policy' = arg_missing_target_policy
    /\ planning_horizon_days' = arg_planning_horizon_days
    /\ planning_horizon_occurrences' = arg_planning_horizon_occurrences
    /\ planning_cursor_utc_ms' = None
    /\ superseded_ack_ids' = {}
    /\ paused_for_target' = IF (arg_target_binding_key # target_binding_key) THEN FALSE ELSE paused_for_target
    /\ ended_reason' = None
    /\ ended_at_utc_ms' = None
    /\ overdue_latest_only' = IF (arg_misfire_policy # "CatchUpWithin") THEN FALSE ELSE overdue_latest_only
    /\ expiry_told' = FALSE
    /\ UnchangedFrame_40dac0de27bb7bd4


UpdatePlanningConfigActive(arg_planning_horizon_days, arg_planning_horizon_occurrences) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ planning_horizon_days' = arg_planning_horizon_days
    /\ planning_horizon_occurrences' = arg_planning_horizon_occurrences
    /\ UnchangedFrame_b30be1988bdcaa5d


UpdatePlanningConfigPaused(arg_planning_horizon_days, arg_planning_horizon_occurrences) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ planning_horizon_days' = arg_planning_horizon_days
    /\ planning_horizon_occurrences' = arg_planning_horizon_occurrences
    /\ UnchangedFrame_b30be1988bdcaa5d


RecordPlanningWindowActive(arg_planning_cursor_utc_ms, arg_next_occurrence_ordinal) ==
    /\ phase = "Active"
    /\ (arg_next_occurrence_ordinal > 0)
    /\ (IF (planning_cursor_utc_ms = None) THEN TRUE ELSE (arg_planning_cursor_utc_ms > (IF "value" \in DOMAIN planning_cursor_utc_ms THEN planning_cursor_utc_ms["value"] ELSE None)))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ planning_cursor_utc_ms' = Some(arg_planning_cursor_utc_ms)
    /\ next_occurrence_ordinal' = arg_next_occurrence_ordinal
    /\ UnchangedFrame_7acd613b3e6fc3fb


SyncTargetSnapshotActive(arg_target_binding_key) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ target_binding_key' = arg_target_binding_key
    /\ UnchangedFrame_1da2a8ba7648622f


SyncTargetSnapshotPaused(arg_target_binding_key) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ target_binding_key' = arg_target_binding_key
    /\ UnchangedFrame_1da2a8ba7648622f


PauseActiveOrPaused(at_utc_ms) ==
    /\ phase = "Active" \/ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ paused_for_target' = FALSE
    /\ UnchangedFrame_eb2a28375cba4852


ResumeActiveOrPaused(at_utc_ms) ==
    /\ phase = "Active" \/ phase = "Paused"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ paused_for_target' = FALSE
    /\ UnchangedFrame_eb2a28375cba4852


PermitWaitTimerRetirementActive(settled, has_pending, has_claimed, has_dispatching, has_awaiting_completion, has_ended) ==
    /\ phase = "Active"
    /\ (~(has_dispatching) /\ ~(has_awaiting_completion))
    /\ (IF settled THEN TRUE ELSE (has_ended /\ ~(has_pending) /\ ~(has_claimed)))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


PermitWaitTimerRetirementPaused(settled, has_pending, has_claimed, has_dispatching, has_awaiting_completion, has_ended) ==
    /\ phase = "Paused"
    /\ (~(has_dispatching) /\ ~(has_awaiting_completion))
    /\ (IF settled THEN TRUE ELSE (has_ended /\ ~(has_pending) /\ ~(has_claimed)))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


DeleteActive(at_utc_ms) ==
    /\ phase = "Active"
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ planning_cursor_utc_ms' = None
    /\ superseded_ack_ids' = {}
    /\ ended_reason' = None
    /\ ended_at_utc_ms' = None
    /\ expiry_told' = FALSE
    /\ UnchangedFrame_df75cbaca842c02a


DeletePaused(at_utc_ms) ==
    /\ phase = "Paused"
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ planning_cursor_utc_ms' = None
    /\ superseded_ack_ids' = {}
    /\ paused_for_target' = FALSE
    /\ ended_reason' = None
    /\ ended_at_utc_ms' = None
    /\ expiry_told' = FALSE
    /\ UnchangedFrame_1d0fb7057a943a7e


DeleteDeleted(at_utc_ms) ==
    /\ phase = "Deleted"
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


ConfirmOccurrencesSupersededActive(occurrence_id, superseding_revision) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ superseded_ack_ids' = IF (superseding_revision = revision) THEN (superseded_ack_ids \cup {occurrence_id}) ELSE superseded_ack_ids
    /\ UnchangedFrame_66cc461f5f327005


ConfirmOccurrencesSupersededPaused(occurrence_id, superseding_revision) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ superseded_ack_ids' = IF (superseding_revision = revision) THEN (superseded_ack_ids \cup {occurrence_id}) ELSE superseded_ack_ids
    /\ UnchangedFrame_66cc461f5f327005


ConfirmOccurrencesSupersededDeleted(occurrence_id, superseding_revision) ==
    /\ phase = "Deleted"
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ superseded_ack_ids' = IF (superseding_revision = revision) THEN (superseded_ack_ids \cup {occurrence_id}) ELSE superseded_ack_ids
    /\ UnchangedFrame_66cc461f5f327005


PauseForTargetActive(at_utc_ms) ==
    /\ phase = "Active"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ paused_for_target' = TRUE
    /\ UnchangedFrame_eb2a28375cba4852


PauseForTargetPaused(at_utc_ms) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


PauseForTargetDeleted(at_utc_ms) ==
    /\ phase = "Deleted"
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


ResumeForTargetPausedForTarget(at_utc_ms) ==
    /\ phase = "Paused"
    /\ (paused_for_target = TRUE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ paused_for_target' = FALSE
    /\ UnchangedFrame_eb2a28375cba4852


ResumeForTargetPausedByName(at_utc_ms) ==
    /\ phase = "Paused"
    /\ (paused_for_target = FALSE)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


ResumeForTargetActive(at_utc_ms) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


ResumeForTargetDeleted(at_utc_ms) ==
    /\ phase = "Deleted"
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


RecordSpentActive(at_utc_ms) ==
    /\ phase = "Active"
    /\ (ended_reason = None)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ ended_reason' = Some("Spent")
    /\ ended_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_2b0116a2df9d9e75


RecordSpentPaused(at_utc_ms) ==
    /\ phase = "Paused"
    /\ (ended_reason = None)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ ended_reason' = Some("Spent")
    /\ ended_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_2b0116a2df9d9e75


RecordSpentActiveEnded(at_utc_ms) ==
    /\ phase = "Active"
    /\ (ended_reason # None)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


RecordSpentPausedEnded(at_utc_ms) ==
    /\ phase = "Paused"
    /\ (ended_reason # None)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


RecordSpentDeleted(at_utc_ms) ==
    /\ phase = "Deleted"
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


ExpireActive(at_utc_ms) ==
    /\ phase = "Active"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None) <= at_utc_ms))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ ended_reason' = Some("Expired")
    /\ ended_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_2b0116a2df9d9e75


ExpirePaused(at_utc_ms) ==
    /\ phase = "Paused"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None) <= at_utc_ms))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ ended_reason' = Some("Expired")
    /\ ended_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_2b0116a2df9d9e75


ExpireActiveNoExpiry(at_utc_ms) ==
    /\ phase = "Active"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms = None))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


ExpirePausedNoExpiry(at_utc_ms) ==
    /\ phase = "Paused"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms = None))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


ExpireActiveBeforeExpiry(at_utc_ms) ==
    /\ phase = "Active"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms # None) /\ (at_utc_ms < (IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None)))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


ExpirePausedBeforeExpiry(at_utc_ms) ==
    /\ phase = "Paused"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms # None) /\ (at_utc_ms < (IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None)))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


ExpireActiveEnded(at_utc_ms) ==
    /\ phase = "Active"
    /\ (ended_reason # None)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


ExpirePausedEnded(at_utc_ms) ==
    /\ phase = "Paused"
    /\ (ended_reason # None)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


ExpireDeleted(at_utc_ms) ==
    /\ phase = "Deleted"
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_24cd56b359b2c1b6


SetExpiryActive(arg_expires_at_utc_ms) ==
    /\ phase = "Active"
    /\ ((ended_reason = None) /\ (planning_cursor_utc_ms = None))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ expires_at_utc_ms' = arg_expires_at_utc_ms
    /\ UnchangedFrame_cd7f54c5e0317a30


SetExpiryPaused(arg_expires_at_utc_ms) ==
    /\ phase = "Paused"
    /\ ((ended_reason = None) /\ (planning_cursor_utc_ms = None))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ expires_at_utc_ms' = arg_expires_at_utc_ms
    /\ UnchangedFrame_cd7f54c5e0317a30


ChooseOverdueActive(latest_only) ==
    /\ phase = "Active"
    /\ ((planning_cursor_utc_ms = None) /\ (IF (latest_only = FALSE) THEN TRUE ELSE (misfire_policy = "CatchUpWithin")))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ overdue_latest_only' = latest_only
    /\ UnchangedFrame_d25e3839b935aa93


ChooseOverduePaused(latest_only) ==
    /\ phase = "Paused"
    /\ ((planning_cursor_utc_ms = None) /\ (IF (latest_only = FALSE) THEN TRUE ELSE (misfire_policy = "CatchUpWithin")))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ overdue_latest_only' = latest_only
    /\ UnchangedFrame_d25e3839b935aa93


RecordExpiryToldActive(at_utc_ms) ==
    /\ phase = "Active"
    /\ ((ended_reason = Some("Expired")) /\ (expiry_told = FALSE) /\ (ended_at_utc_ms # None) /\ ((IF "value" \in DOMAIN ended_at_utc_ms THEN ended_at_utc_ms["value"] ELSE None) <= at_utc_ms))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ expiry_told' = TRUE
    /\ UnchangedFrame_d156a1be33af5dd3


RecordExpiryToldPaused(at_utc_ms) ==
    /\ phase = "Paused"
    /\ ((ended_reason = Some("Expired")) /\ (expiry_told = FALSE) /\ (ended_at_utc_ms # None) /\ ((IF "value" \in DOMAIN ended_at_utc_ms THEN ended_at_utc_ms["value"] ELSE None) <= at_utc_ms))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ expiry_told' = TRUE
    /\ UnchangedFrame_d156a1be33af5dd3


Next ==
    \/ (phase = "Active") /\ \E arg_schedule_id \in ScheduleIdValues : \E arg_trigger_key \in TriggerKeyValues : \E arg_target_binding_key \in TargetBindingIdValues : \E arg_misfire_policy \in MisfirePolicyValues : \E arg_overlap_policy \in OverlapPolicyValues : \E arg_missing_target_policy \in MissingTargetPolicyValues : \E arg_planning_horizon_days \in OptionU64Values : \E arg_planning_horizon_occurrences \in OptionU64Values : CreateSchedule(arg_schedule_id, arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences)
    \/ (phase = "Active") /\ \E arg_trigger_key \in TriggerKeyValues : \E arg_target_binding_key \in TargetBindingIdValues : \E arg_misfire_policy \in MisfirePolicyValues : \E arg_overlap_policy \in OverlapPolicyValues : \E arg_missing_target_policy \in MissingTargetPolicyValues : \E arg_planning_horizon_days \in 0..2 : \E arg_planning_horizon_occurrences \in 0..2 : \E at_utc_ms \in 0..2 : ReviseActive(arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences, at_utc_ms)
    \/ (phase = "Paused") /\ \E arg_trigger_key \in TriggerKeyValues : \E arg_target_binding_key \in TargetBindingIdValues : \E arg_misfire_policy \in MisfirePolicyValues : \E arg_overlap_policy \in OverlapPolicyValues : \E arg_missing_target_policy \in MissingTargetPolicyValues : \E arg_planning_horizon_days \in 0..2 : \E arg_planning_horizon_occurrences \in 0..2 : \E at_utc_ms \in 0..2 : RevisePaused(arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences, at_utc_ms)
    \/ (phase = "Active") /\ \E arg_planning_horizon_days \in 0..2 : \E arg_planning_horizon_occurrences \in 0..2 : UpdatePlanningConfigActive(arg_planning_horizon_days, arg_planning_horizon_occurrences)
    \/ (phase = "Paused") /\ \E arg_planning_horizon_days \in 0..2 : \E arg_planning_horizon_occurrences \in 0..2 : UpdatePlanningConfigPaused(arg_planning_horizon_days, arg_planning_horizon_occurrences)
    \/ (phase = "Active") /\ \E arg_planning_cursor_utc_ms \in 0..2 : \E arg_next_occurrence_ordinal \in 0..2 : RecordPlanningWindowActive(arg_planning_cursor_utc_ms, arg_next_occurrence_ordinal)
    \/ (phase = "Active") /\ \E arg_target_binding_key \in TargetBindingIdValues : SyncTargetSnapshotActive(arg_target_binding_key)
    \/ (phase = "Paused") /\ \E arg_target_binding_key \in TargetBindingIdValues : SyncTargetSnapshotPaused(arg_target_binding_key)
    \/ (phase = "Active" \/ phase = "Paused") /\ \E at_utc_ms \in 0..2 : PauseActiveOrPaused(at_utc_ms)
    \/ (phase = "Active" \/ phase = "Paused") /\ \E at_utc_ms \in 0..2 : ResumeActiveOrPaused(at_utc_ms)
    \/ (phase = "Active") /\ \E settled \in BOOLEAN : \E has_pending \in BOOLEAN : \E has_claimed \in BOOLEAN : \E has_ended \in BOOLEAN : PermitWaitTimerRetirementActive(settled, has_pending, has_claimed, FALSE, FALSE, has_ended)
    \/ (phase = "Paused") /\ \E settled \in BOOLEAN : \E has_pending \in BOOLEAN : \E has_claimed \in BOOLEAN : \E has_ended \in BOOLEAN : PermitWaitTimerRetirementPaused(settled, has_pending, has_claimed, FALSE, FALSE, has_ended)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : DeleteActive(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : DeletePaused(at_utc_ms)
    \/ (phase = "Deleted") /\ \E at_utc_ms \in 0..2 : DeleteDeleted(at_utc_ms)
    \/ (phase = "Active") /\ \E occurrence_id \in OccurrenceIdValues : \E superseding_revision \in 0..2 : ConfirmOccurrencesSupersededActive(occurrence_id, superseding_revision)
    \/ (phase = "Paused") /\ \E occurrence_id \in OccurrenceIdValues : \E superseding_revision \in 0..2 : ConfirmOccurrencesSupersededPaused(occurrence_id, superseding_revision)
    \/ (phase = "Deleted") /\ \E occurrence_id \in OccurrenceIdValues : \E superseding_revision \in 0..2 : ConfirmOccurrencesSupersededDeleted(occurrence_id, superseding_revision)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : PauseForTargetActive(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : PauseForTargetPaused(at_utc_ms)
    \/ (phase = "Deleted") /\ \E at_utc_ms \in 0..2 : PauseForTargetDeleted(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : ResumeForTargetPausedForTarget(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : ResumeForTargetPausedByName(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : ResumeForTargetActive(at_utc_ms)
    \/ (phase = "Deleted") /\ \E at_utc_ms \in 0..2 : ResumeForTargetDeleted(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : RecordSpentActive(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : RecordSpentPaused(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : RecordSpentActiveEnded(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : RecordSpentPausedEnded(at_utc_ms)
    \/ (phase = "Deleted") /\ \E at_utc_ms \in 0..2 : RecordSpentDeleted(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : ExpireActive(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : ExpirePaused(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : ExpireActiveNoExpiry(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : ExpirePausedNoExpiry(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : ExpireActiveBeforeExpiry(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : ExpirePausedBeforeExpiry(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : ExpireActiveEnded(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : ExpirePausedEnded(at_utc_ms)
    \/ (phase = "Deleted") /\ \E at_utc_ms \in 0..2 : ExpireDeleted(at_utc_ms)
    \/ (phase = "Active") /\ \E arg_expires_at_utc_ms \in OptionU64Values : SetExpiryActive(arg_expires_at_utc_ms)
    \/ (phase = "Paused") /\ \E arg_expires_at_utc_ms \in OptionU64Values : SetExpiryPaused(arg_expires_at_utc_ms)
    \/ (phase = "Active") /\ \E latest_only \in BOOLEAN : ChooseOverdueActive(latest_only)
    \/ (phase = "Paused") /\ \E latest_only \in BOOLEAN : ChooseOverduePaused(latest_only)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : RecordExpiryToldActive(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : RecordExpiryToldPaused(at_utc_ms)
    \/ TerminalStutter

revision_is_positive == (revision > 0)
deleted_has_no_planning_cursor == (IF (phase # "Deleted") THEN TRUE ELSE (planning_cursor_utc_ms = None))
paused_for_target_only_while_paused == (IF (paused_for_target = FALSE) THEN TRUE ELSE (phase = "Paused"))
planning_cursor_requires_occurrence_progress == (IF (planning_cursor_utc_ms = None) THEN TRUE ELSE (next_occurrence_ordinal > 0))
ended_reason_and_time_are_set_together == (IF ((ended_reason = None) /\ (ended_at_utc_ms = None)) THEN TRUE ELSE ((ended_reason # None) /\ (ended_at_utc_ms # None)))
deleted_is_not_ended == (IF (phase # "Deleted") THEN TRUE ELSE (ended_reason = None))
expired_only_at_or_after_its_expiry == (IF (ended_reason # Some("Expired")) THEN TRUE ELSE ((expires_at_utc_ms # None) /\ (ended_at_utc_ms # None) /\ ((IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None) <= (IF "value" \in DOMAIN ended_at_utc_ms THEN ended_at_utc_ms["value"] ELSE None))))
expiry_told_only_after_expiry == (IF (expiry_told = FALSE) THEN TRUE ELSE (ended_reason = Some("Expired")))
latest_only_only_under_catch_up_within == (IF (overdue_latest_only = FALSE) THEN TRUE ELSE (misfire_policy = "CatchUpWithin"))

CiStateConstraint == /\ model_step_count <= 6 /\ Cardinality(superseded_ack_ids) <= 1
DeepStateConstraint == /\ model_step_count <= 8 /\ Cardinality(superseded_ack_ids) <= 2

Spec == Init /\ [][Next]_vars

THEOREM Spec => []revision_is_positive
THEOREM Spec => []deleted_has_no_planning_cursor
THEOREM Spec => []paused_for_target_only_while_paused
THEOREM Spec => []planning_cursor_requires_occurrence_progress
THEOREM Spec => []ended_reason_and_time_are_set_together
THEOREM Spec => []deleted_is_not_ended
THEOREM Spec => []expired_only_at_or_after_its_expiry
THEOREM Spec => []expiry_told_only_after_expiry
THEOREM Spec => []latest_only_only_under_catch_up_within

=============================================================================
