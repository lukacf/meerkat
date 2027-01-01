---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Create " \o IF ((MisfirePolicyValues) # {} /\ (MissingTargetPolicyValues) # {} /\ (OptionU64Values) # {} /\ (OverlapPolicyValues) # {} /\ (ScheduleIdValues) # {} /\ (TargetBindingIdValues) # {} /\ (TriggerKeyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Revise " \o IF ((0..2) # {} /\ (MisfirePolicyValues) # {} /\ (MissingTargetPolicyValues) # {} /\ (OverlapPolicyValues) # {} /\ (TargetBindingIdValues) # {} /\ (TriggerKeyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:UpdatePlanningConfig " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordPlanningWindow " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SyncTargetSnapshot " \o IF ((TargetBindingIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Pause " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Resume " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Delete " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConfirmOccurrencesSuperseded " \o IF ((0..2) # {} /\ (OccurrenceIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:PauseForTarget " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResumeForTarget " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordSpent " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Expire " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SetExpiry " \o IF ((OptionU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ChooseOverdue " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordExpiryTold " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:PermitWaitTimerRetirement " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_CreateSchedule ==
    /\ phase = "Active"

GuardEnabled_ReviseActive ==
    /\ phase = "Active"

GuardEnabled_RevisePaused ==
    /\ phase = "Paused"

GuardEnabled_UpdatePlanningConfigActive ==
    /\ phase = "Active"

GuardEnabled_UpdatePlanningConfigPaused ==
    /\ phase = "Paused"

GuardEnabled_RecordPlanningWindowActive(arg_planning_cursor_utc_ms, arg_next_occurrence_ordinal) ==
    /\ phase = "Active"
    /\ (arg_next_occurrence_ordinal > 0)
    /\ (IF (planning_cursor_utc_ms = None) THEN TRUE ELSE (arg_planning_cursor_utc_ms > (IF "value" \in DOMAIN planning_cursor_utc_ms THEN planning_cursor_utc_ms["value"] ELSE None)))

GuardEnabled_SyncTargetSnapshotActive ==
    /\ phase = "Active"

GuardEnabled_SyncTargetSnapshotPaused ==
    /\ phase = "Paused"

GuardEnabled_PauseActiveOrPaused ==
    /\ phase = "Active" \/ phase = "Paused"

GuardEnabled_ResumeActiveOrPaused ==
    /\ phase = "Active" \/ phase = "Paused"

GuardEnabled_PermitWaitTimerRetirementActive(settled, has_pending, has_claimed, has_dispatching, has_awaiting_completion, has_ended) ==
    /\ phase = "Active"
    /\ (~(has_dispatching) /\ ~(has_awaiting_completion))
    /\ (IF settled THEN TRUE ELSE (has_ended /\ ~(has_pending) /\ ~(has_claimed)))

GuardEnabled_PermitWaitTimerRetirementPaused(settled, has_pending, has_claimed, has_dispatching, has_awaiting_completion, has_ended) ==
    /\ phase = "Paused"
    /\ (~(has_dispatching) /\ ~(has_awaiting_completion))
    /\ (IF settled THEN TRUE ELSE (has_ended /\ ~(has_pending) /\ ~(has_claimed)))

GuardEnabled_DeleteActive ==
    /\ phase = "Active"

GuardEnabled_DeletePaused ==
    /\ phase = "Paused"

GuardEnabled_DeleteDeleted ==
    /\ phase = "Deleted"

GuardEnabled_ConfirmOccurrencesSupersededActive ==
    /\ phase = "Active"

GuardEnabled_ConfirmOccurrencesSupersededPaused ==
    /\ phase = "Paused"

GuardEnabled_ConfirmOccurrencesSupersededDeleted ==
    /\ phase = "Deleted"

GuardEnabled_PauseForTargetActive ==
    /\ phase = "Active"

GuardEnabled_PauseForTargetPaused ==
    /\ phase = "Paused"

GuardEnabled_PauseForTargetDeleted ==
    /\ phase = "Deleted"

GuardEnabled_ResumeForTargetPausedForTarget ==
    /\ phase = "Paused"
    /\ (paused_for_target = TRUE)

GuardEnabled_ResumeForTargetPausedByName ==
    /\ phase = "Paused"
    /\ (paused_for_target = FALSE)

GuardEnabled_ResumeForTargetActive ==
    /\ phase = "Active"

GuardEnabled_ResumeForTargetDeleted ==
    /\ phase = "Deleted"

GuardEnabled_RecordSpentActive ==
    /\ phase = "Active"
    /\ (ended_reason = None)

GuardEnabled_RecordSpentPaused ==
    /\ phase = "Paused"
    /\ (ended_reason = None)

GuardEnabled_RecordSpentActiveEnded ==
    /\ phase = "Active"
    /\ (ended_reason # None)

GuardEnabled_RecordSpentPausedEnded ==
    /\ phase = "Paused"
    /\ (ended_reason # None)

GuardEnabled_RecordSpentDeleted ==
    /\ phase = "Deleted"

GuardEnabled_ExpireActive(at_utc_ms) ==
    /\ phase = "Active"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None) <= at_utc_ms))

GuardEnabled_ExpirePaused(at_utc_ms) ==
    /\ phase = "Paused"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None) <= at_utc_ms))

GuardEnabled_ExpireActiveNoExpiry ==
    /\ phase = "Active"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms = None))

GuardEnabled_ExpirePausedNoExpiry ==
    /\ phase = "Paused"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms = None))

GuardEnabled_ExpireActiveBeforeExpiry(at_utc_ms) ==
    /\ phase = "Active"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms # None) /\ (at_utc_ms < (IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None)))

GuardEnabled_ExpirePausedBeforeExpiry(at_utc_ms) ==
    /\ phase = "Paused"
    /\ ((ended_reason = None) /\ (expires_at_utc_ms # None) /\ (at_utc_ms < (IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None)))

GuardEnabled_ExpireActiveEnded ==
    /\ phase = "Active"
    /\ (ended_reason # None)

GuardEnabled_ExpirePausedEnded ==
    /\ phase = "Paused"
    /\ (ended_reason # None)

GuardEnabled_ExpireDeleted ==
    /\ phase = "Deleted"

GuardEnabled_SetExpiryActive ==
    /\ phase = "Active"
    /\ ((ended_reason = None) /\ (planning_cursor_utc_ms = None))

GuardEnabled_SetExpiryPaused ==
    /\ phase = "Paused"
    /\ ((ended_reason = None) /\ (planning_cursor_utc_ms = None))

GuardEnabled_ChooseOverdueActive(latest_only) ==
    /\ phase = "Active"
    /\ ((planning_cursor_utc_ms = None) /\ (IF (latest_only = FALSE) THEN TRUE ELSE (misfire_policy = "CatchUpWithin")))

GuardEnabled_ChooseOverduePaused(latest_only) ==
    /\ phase = "Paused"
    /\ ((planning_cursor_utc_ms = None) /\ (IF (latest_only = FALSE) THEN TRUE ELSE (misfire_policy = "CatchUpWithin")))

GuardEnabled_RecordExpiryToldActive(at_utc_ms) ==
    /\ phase = "Active"
    /\ ((ended_reason = Some("Expired")) /\ (expiry_told = FALSE) /\ (ended_at_utc_ms # None) /\ ((IF "value" \in DOMAIN ended_at_utc_ms THEN ended_at_utc_ms["value"] ELSE None) <= at_utc_ms))

GuardEnabled_RecordExpiryToldPaused(at_utc_ms) ==
    /\ phase = "Paused"
    /\ ((ended_reason = Some("Expired")) /\ (expiry_told = FALSE) /\ (ended_at_utc_ms # None) /\ ((IF "value" \in DOMAIN ended_at_utc_ms THEN ended_at_utc_ms["value"] ELSE None) <= at_utc_ms))

Checked_CreateSchedule(arg_schedule_id, arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences) ==
    /\ CreateSchedule(arg_schedule_id, arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences)
    /\ ambiguous_transition' = FALSE

Checked_ReviseActive(arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences, at_utc_ms) ==
    /\ ReviseActive(arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_RevisePaused(arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences, at_utc_ms) ==
    /\ RevisePaused(arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_UpdatePlanningConfigActive(arg_planning_horizon_days, arg_planning_horizon_occurrences) ==
    /\ UpdatePlanningConfigActive(arg_planning_horizon_days, arg_planning_horizon_occurrences)
    /\ ambiguous_transition' = FALSE

Checked_UpdatePlanningConfigPaused(arg_planning_horizon_days, arg_planning_horizon_occurrences) ==
    /\ UpdatePlanningConfigPaused(arg_planning_horizon_days, arg_planning_horizon_occurrences)
    /\ ambiguous_transition' = FALSE

Checked_RecordPlanningWindowActive(arg_planning_cursor_utc_ms, arg_next_occurrence_ordinal) ==
    /\ RecordPlanningWindowActive(arg_planning_cursor_utc_ms, arg_next_occurrence_ordinal)
    /\ ambiguous_transition' = FALSE

Checked_SyncTargetSnapshotActive(arg_target_binding_key) ==
    /\ SyncTargetSnapshotActive(arg_target_binding_key)
    /\ ambiguous_transition' = FALSE

Checked_SyncTargetSnapshotPaused(arg_target_binding_key) ==
    /\ SyncTargetSnapshotPaused(arg_target_binding_key)
    /\ ambiguous_transition' = FALSE

Checked_PauseActiveOrPaused(at_utc_ms) ==
    /\ PauseActiveOrPaused(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ResumeActiveOrPaused(at_utc_ms) ==
    /\ ResumeActiveOrPaused(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_PermitWaitTimerRetirementActive(settled, has_pending, has_claimed, has_dispatching, has_awaiting_completion, has_ended) ==
    /\ PermitWaitTimerRetirementActive(settled, has_pending, has_claimed, has_dispatching, has_awaiting_completion, has_ended)
    /\ ambiguous_transition' = FALSE

Checked_PermitWaitTimerRetirementPaused(settled, has_pending, has_claimed, has_dispatching, has_awaiting_completion, has_ended) ==
    /\ PermitWaitTimerRetirementPaused(settled, has_pending, has_claimed, has_dispatching, has_awaiting_completion, has_ended)
    /\ ambiguous_transition' = FALSE

Checked_DeleteActive(at_utc_ms) ==
    /\ DeleteActive(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_DeletePaused(at_utc_ms) ==
    /\ DeletePaused(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_DeleteDeleted(at_utc_ms) ==
    /\ DeleteDeleted(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ConfirmOccurrencesSupersededActive(occurrence_id, superseding_revision) ==
    /\ ConfirmOccurrencesSupersededActive(occurrence_id, superseding_revision)
    /\ ambiguous_transition' = FALSE

Checked_ConfirmOccurrencesSupersededPaused(occurrence_id, superseding_revision) ==
    /\ ConfirmOccurrencesSupersededPaused(occurrence_id, superseding_revision)
    /\ ambiguous_transition' = FALSE

Checked_ConfirmOccurrencesSupersededDeleted(occurrence_id, superseding_revision) ==
    /\ ConfirmOccurrencesSupersededDeleted(occurrence_id, superseding_revision)
    /\ ambiguous_transition' = FALSE

Checked_PauseForTargetActive(at_utc_ms) ==
    /\ PauseForTargetActive(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_PauseForTargetPaused(at_utc_ms) ==
    /\ PauseForTargetPaused(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_PauseForTargetDeleted(at_utc_ms) ==
    /\ PauseForTargetDeleted(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ResumeForTargetPausedForTarget(at_utc_ms) ==
    /\ GuardEnabled_ResumeForTargetPausedForTarget
    /\ IF ((GuardEnabled_ResumeForTargetPausedByName))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResumeForTargetPausedForTarget(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ResumeForTargetPausedByName(at_utc_ms) ==
    /\ GuardEnabled_ResumeForTargetPausedByName
    /\ IF ((GuardEnabled_ResumeForTargetPausedForTarget))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResumeForTargetPausedByName(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ResumeForTargetActive(at_utc_ms) ==
    /\ ResumeForTargetActive(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ResumeForTargetDeleted(at_utc_ms) ==
    /\ ResumeForTargetDeleted(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_RecordSpentActive(at_utc_ms) ==
    /\ GuardEnabled_RecordSpentActive
    /\ IF ((GuardEnabled_RecordSpentActiveEnded))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordSpentActive(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordSpentPaused(at_utc_ms) ==
    /\ GuardEnabled_RecordSpentPaused
    /\ IF ((GuardEnabled_RecordSpentPausedEnded))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordSpentPaused(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordSpentActiveEnded(at_utc_ms) ==
    /\ GuardEnabled_RecordSpentActiveEnded
    /\ IF ((GuardEnabled_RecordSpentActive))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordSpentActiveEnded(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordSpentPausedEnded(at_utc_ms) ==
    /\ GuardEnabled_RecordSpentPausedEnded
    /\ IF ((GuardEnabled_RecordSpentPaused))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordSpentPausedEnded(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordSpentDeleted(at_utc_ms) ==
    /\ RecordSpentDeleted(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireActive(at_utc_ms) ==
    /\ GuardEnabled_ExpireActive(at_utc_ms)
    /\ IF ((GuardEnabled_ExpireActiveNoExpiry) \/ (GuardEnabled_ExpireActiveBeforeExpiry(at_utc_ms)) \/ (GuardEnabled_ExpireActiveEnded))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireActive(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpirePaused(at_utc_ms) ==
    /\ GuardEnabled_ExpirePaused(at_utc_ms)
    /\ IF ((GuardEnabled_ExpirePausedNoExpiry) \/ (GuardEnabled_ExpirePausedBeforeExpiry(at_utc_ms)) \/ (GuardEnabled_ExpirePausedEnded))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpirePaused(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireActiveNoExpiry(at_utc_ms) ==
    /\ GuardEnabled_ExpireActiveNoExpiry
    /\ IF ((GuardEnabled_ExpireActive(at_utc_ms)) \/ (GuardEnabled_ExpireActiveBeforeExpiry(at_utc_ms)) \/ (GuardEnabled_ExpireActiveEnded))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireActiveNoExpiry(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpirePausedNoExpiry(at_utc_ms) ==
    /\ GuardEnabled_ExpirePausedNoExpiry
    /\ IF ((GuardEnabled_ExpirePaused(at_utc_ms)) \/ (GuardEnabled_ExpirePausedBeforeExpiry(at_utc_ms)) \/ (GuardEnabled_ExpirePausedEnded))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpirePausedNoExpiry(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireActiveBeforeExpiry(at_utc_ms) ==
    /\ GuardEnabled_ExpireActiveBeforeExpiry(at_utc_ms)
    /\ IF ((GuardEnabled_ExpireActive(at_utc_ms)) \/ (GuardEnabled_ExpireActiveNoExpiry) \/ (GuardEnabled_ExpireActiveEnded))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireActiveBeforeExpiry(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpirePausedBeforeExpiry(at_utc_ms) ==
    /\ GuardEnabled_ExpirePausedBeforeExpiry(at_utc_ms)
    /\ IF ((GuardEnabled_ExpirePaused(at_utc_ms)) \/ (GuardEnabled_ExpirePausedNoExpiry) \/ (GuardEnabled_ExpirePausedEnded))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpirePausedBeforeExpiry(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireActiveEnded(at_utc_ms) ==
    /\ GuardEnabled_ExpireActiveEnded
    /\ IF ((GuardEnabled_ExpireActive(at_utc_ms)) \/ (GuardEnabled_ExpireActiveNoExpiry) \/ (GuardEnabled_ExpireActiveBeforeExpiry(at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireActiveEnded(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpirePausedEnded(at_utc_ms) ==
    /\ GuardEnabled_ExpirePausedEnded
    /\ IF ((GuardEnabled_ExpirePaused(at_utc_ms)) \/ (GuardEnabled_ExpirePausedNoExpiry) \/ (GuardEnabled_ExpirePausedBeforeExpiry(at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpirePausedEnded(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireDeleted(at_utc_ms) ==
    /\ ExpireDeleted(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_SetExpiryActive(arg_expires_at_utc_ms) ==
    /\ SetExpiryActive(arg_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_SetExpiryPaused(arg_expires_at_utc_ms) ==
    /\ SetExpiryPaused(arg_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ChooseOverdueActive(latest_only) ==
    /\ ChooseOverdueActive(latest_only)
    /\ ambiguous_transition' = FALSE

Checked_ChooseOverduePaused(latest_only) ==
    /\ ChooseOverduePaused(latest_only)
    /\ ambiguous_transition' = FALSE

Checked_RecordExpiryToldActive(at_utc_ms) ==
    /\ RecordExpiryToldActive(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_RecordExpiryToldPaused(at_utc_ms) ==
    /\ RecordExpiryToldPaused(at_utc_ms)
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Active") /\ \E arg_schedule_id \in ScheduleIdValues : \E arg_trigger_key \in TriggerKeyValues : \E arg_target_binding_key \in TargetBindingIdValues : \E arg_misfire_policy \in MisfirePolicyValues : \E arg_overlap_policy \in OverlapPolicyValues : \E arg_missing_target_policy \in MissingTargetPolicyValues : \E arg_planning_horizon_days \in OptionU64Values : \E arg_planning_horizon_occurrences \in OptionU64Values : Checked_CreateSchedule(arg_schedule_id, arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences)
    \/ (phase = "Active") /\ \E arg_trigger_key \in TriggerKeyValues : \E arg_target_binding_key \in TargetBindingIdValues : \E arg_misfire_policy \in MisfirePolicyValues : \E arg_overlap_policy \in OverlapPolicyValues : \E arg_missing_target_policy \in MissingTargetPolicyValues : \E arg_planning_horizon_days \in 0..2 : \E arg_planning_horizon_occurrences \in 0..2 : \E at_utc_ms \in 0..2 : Checked_ReviseActive(arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences, at_utc_ms)
    \/ (phase = "Paused") /\ \E arg_trigger_key \in TriggerKeyValues : \E arg_target_binding_key \in TargetBindingIdValues : \E arg_misfire_policy \in MisfirePolicyValues : \E arg_overlap_policy \in OverlapPolicyValues : \E arg_missing_target_policy \in MissingTargetPolicyValues : \E arg_planning_horizon_days \in 0..2 : \E arg_planning_horizon_occurrences \in 0..2 : \E at_utc_ms \in 0..2 : Checked_RevisePaused(arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_overlap_policy, arg_missing_target_policy, arg_planning_horizon_days, arg_planning_horizon_occurrences, at_utc_ms)
    \/ (phase = "Active") /\ \E arg_planning_horizon_days \in 0..2 : \E arg_planning_horizon_occurrences \in 0..2 : Checked_UpdatePlanningConfigActive(arg_planning_horizon_days, arg_planning_horizon_occurrences)
    \/ (phase = "Paused") /\ \E arg_planning_horizon_days \in 0..2 : \E arg_planning_horizon_occurrences \in 0..2 : Checked_UpdatePlanningConfigPaused(arg_planning_horizon_days, arg_planning_horizon_occurrences)
    \/ (phase = "Active") /\ \E arg_planning_cursor_utc_ms \in 0..2 : \E arg_next_occurrence_ordinal \in 0..2 : Checked_RecordPlanningWindowActive(arg_planning_cursor_utc_ms, arg_next_occurrence_ordinal)
    \/ (phase = "Active") /\ \E arg_target_binding_key \in TargetBindingIdValues : Checked_SyncTargetSnapshotActive(arg_target_binding_key)
    \/ (phase = "Paused") /\ \E arg_target_binding_key \in TargetBindingIdValues : Checked_SyncTargetSnapshotPaused(arg_target_binding_key)
    \/ (phase = "Active" \/ phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_PauseActiveOrPaused(at_utc_ms)
    \/ (phase = "Active" \/ phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_ResumeActiveOrPaused(at_utc_ms)
    \/ (phase = "Active") /\ \E settled \in BOOLEAN : \E has_pending \in BOOLEAN : \E has_claimed \in BOOLEAN : \E has_ended \in BOOLEAN : Checked_PermitWaitTimerRetirementActive(settled, has_pending, has_claimed, FALSE, FALSE, has_ended)
    \/ (phase = "Paused") /\ \E settled \in BOOLEAN : \E has_pending \in BOOLEAN : \E has_claimed \in BOOLEAN : \E has_ended \in BOOLEAN : Checked_PermitWaitTimerRetirementPaused(settled, has_pending, has_claimed, FALSE, FALSE, has_ended)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : Checked_DeleteActive(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_DeletePaused(at_utc_ms)
    \/ (phase = "Deleted") /\ \E at_utc_ms \in 0..2 : Checked_DeleteDeleted(at_utc_ms)
    \/ (phase = "Active") /\ \E occurrence_id \in OccurrenceIdValues : \E superseding_revision \in 0..2 : Checked_ConfirmOccurrencesSupersededActive(occurrence_id, superseding_revision)
    \/ (phase = "Paused") /\ \E occurrence_id \in OccurrenceIdValues : \E superseding_revision \in 0..2 : Checked_ConfirmOccurrencesSupersededPaused(occurrence_id, superseding_revision)
    \/ (phase = "Deleted") /\ \E occurrence_id \in OccurrenceIdValues : \E superseding_revision \in 0..2 : Checked_ConfirmOccurrencesSupersededDeleted(occurrence_id, superseding_revision)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : Checked_PauseForTargetActive(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_PauseForTargetPaused(at_utc_ms)
    \/ (phase = "Deleted") /\ \E at_utc_ms \in 0..2 : Checked_PauseForTargetDeleted(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_ResumeForTargetPausedForTarget(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_ResumeForTargetPausedByName(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : Checked_ResumeForTargetActive(at_utc_ms)
    \/ (phase = "Deleted") /\ \E at_utc_ms \in 0..2 : Checked_ResumeForTargetDeleted(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : Checked_RecordSpentActive(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_RecordSpentPaused(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : Checked_RecordSpentActiveEnded(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_RecordSpentPausedEnded(at_utc_ms)
    \/ (phase = "Deleted") /\ \E at_utc_ms \in 0..2 : Checked_RecordSpentDeleted(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : Checked_ExpireActive(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_ExpirePaused(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : Checked_ExpireActiveNoExpiry(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_ExpirePausedNoExpiry(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : Checked_ExpireActiveBeforeExpiry(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_ExpirePausedBeforeExpiry(at_utc_ms)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : Checked_ExpireActiveEnded(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_ExpirePausedEnded(at_utc_ms)
    \/ (phase = "Deleted") /\ \E at_utc_ms \in 0..2 : Checked_ExpireDeleted(at_utc_ms)
    \/ (phase = "Active") /\ \E arg_expires_at_utc_ms \in OptionU64Values : Checked_SetExpiryActive(arg_expires_at_utc_ms)
    \/ (phase = "Paused") /\ \E arg_expires_at_utc_ms \in OptionU64Values : Checked_SetExpiryPaused(arg_expires_at_utc_ms)
    \/ (phase = "Active") /\ \E latest_only \in BOOLEAN : Checked_ChooseOverdueActive(latest_only)
    \/ (phase = "Paused") /\ \E latest_only \in BOOLEAN : Checked_ChooseOverduePaused(latest_only)
    \/ (phase = "Active") /\ \E at_utc_ms \in 0..2 : Checked_RecordExpiryToldActive(at_utc_ms)
    \/ (phase = "Paused") /\ \E at_utc_ms \in 0..2 : Checked_RecordExpiryToldPaused(at_utc_ms)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
