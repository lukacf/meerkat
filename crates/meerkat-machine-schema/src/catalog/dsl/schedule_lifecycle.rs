use super::OptionValueExt;
use meerkat_machine_dsl::machine;

machine! {
    machine ScheduleLifecycleMachine {
        version: 1,
        rust: "self" / "catalog::dsl::schedule_lifecycle",

        state {
            schedule_id: ScheduleId,
            lifecycle_phase: ScheduleLifecycleState,
            revision: u64,
            trigger_key: TriggerKey,
            target_binding_key: TargetBindingId,
            misfire_policy: Enum<MisfirePolicy>,
            overlap_policy: Enum<OverlapPolicy>,
            missing_target_policy: Enum<MissingTargetPolicy>,
            planning_horizon_days: u64,
            planning_horizon_occurrences: u64,
            planning_cursor_utc_ms: Option<u64>,
            next_occurrence_ordinal: u64,
            // Reciprocal-ack accumulator (wave-d D-f): occurrence ids
            // whose supersession the occurrence authority has confirmed.
            // The schedule side observes the completion of the
            // SupersedePendingOccurrences route by counting acks rather
            // than assuming every in-flight Supersede landed.
            //
            // Bounded retention: the set holds only the acknowledgements of
            // the latest supersession, the one at `revision`. Revise* and
            // Delete* (the only arms that bump `revision` and emit
            // SupersedePendingOccurrences) drop every recorded id before the
            // new supersession's acknowledgements arrive, since each of them
            // answers an earlier revision; ConfirmOccurrencesSuperseded*
            // record an acknowledgement only when its `superseding_revision`
            // is `revision`. A set stored before this bound (any size, ids of
            // any earlier revision) recovers unchanged, since no invariant
            // reads it, and the next Revise*, DeleteActive or DeletePaused of
            // a live schedule drops it. A schedule deleted before the bound
            // keeps the set it was deleted with: no Revise* arm runs from
            // Deleted, and DeleteDeleted changes nothing.
            superseded_ack_ids: Set<OccurrenceId>,
            // Whose pause this is. A schedule paused because its target
            // stopped taking deliveries (PauseForTarget) is paused for its
            // target, and only such a pause ends when the target takes
            // deliveries again (ResumeForTarget). A pause or a resume
            // somebody asks for by name (Pause, Resume) takes the schedule
            // over: it is theirs from then on, and nothing that follows the
            // target resumes it. True only while Paused. A state stored
            // before this field recovers as false: every pause it holds is
            // somebody's own.
            paused_for_target: bool,
            // Why the schedule has ended, and when. A schedule ends without
            // leaving its phase: it stays Active or Paused, and the end is
            // the fact beside the phase that nothing more is coming under
            // the definition it has. `Spent`: its trigger can yield no
            // further due time and every occurrence of its revision is
            // terminal (RecordSpent). Both members are set together and
            // cleared together: a redefinition (Revise*) gives the schedule
            // a trigger again, and a delete leaves a tombstone, which is
            // not an ended schedule. A state stored before these members
            // recovers with neither: not ended.
            ended_reason: Option<Enum<ScheduleEndReason>>,
            ended_at_utc_ms: Option<u64>,
            // The expiry the schedule's author set, if any: no due time after
            // it is planned, and once it has passed the schedule ends as
            // `Expired` (Expire), whatever its trigger could still yield. It
            // is part of the definition and is set, moved and removed by
            // SetExpiry alone: a create starts with none and a revise keeps
            // what the schedule has. A state stored before this member
            // recovers with none: the schedule does not expire.
            expires_at_utc_ms: Option<u64>,
            // Which overdue occurrences fire when several of the schedule
            // are due at once inside its catch-up window, as after an
            // outage: each one (false), or the newest only (true). It is
            // part of the definition beside the misfire policy. A named
            // choice arrives by ChooseOverdue alone (the newest only is
            // refused beside a policy that does not catch up). A create
            // fires each, and a revise keeps the choice the schedule has
            // while the policy it is given catches up and gives it up
            // otherwise. The decision is this machine's: no shell sets the
            // member. A state stored before it recovers as false: each
            // overdue occurrence fires.
            overdue_latest_only: bool,
            // Whether the schedule's host was told that the schedule
            // expired. A schedule that expires naming no successor owes its
            // host that one telling; the host reports it done
            // (RecordExpiryTold) and until then the planner offers it again
            // at each visit. Only an expired schedule holds it, and whatever
            // clears the end clears it. A state stored before the member
            // recovers as false.
            expiry_told: bool,
        }

        init(Active) {
            schedule_id = "schedule-0",
            revision = 1,
            trigger_key = "trigger-0",
            target_binding_key = "target-0",
            misfire_policy = MisfirePolicy::Skip,
            overlap_policy = OverlapPolicy::SkipIfRunning,
            missing_target_policy = MissingTargetPolicy::MarkMisfired,
            planning_horizon_days = 30,
            planning_horizon_occurrences = 64,
            planning_cursor_utc_ms = None,
            next_occurrence_ordinal = 0,
            superseded_ack_ids = EmptySet,
            paused_for_target = false,
            ended_reason = None,
            ended_at_utc_ms = None,
            expires_at_utc_ms = None,
            overdue_latest_only = false,
            expiry_told = false,
        }

        terminal [Deleted]

        phase ScheduleLifecycleState {
            Active,
            Paused,
            Deleted,
        }

        input ScheduleLifecycleInput {
            Create {
                schedule_id: ScheduleId,
                trigger_key: TriggerKey,
                target_binding_key: TargetBindingId,
                misfire_policy: Enum<MisfirePolicy>,
                overlap_policy: Enum<OverlapPolicy>,
                missing_target_policy: Enum<MissingTargetPolicy>,
                planning_horizon_days: Option<u64>,
                planning_horizon_occurrences: Option<u64>,
            },
            Revise {
                trigger_key: TriggerKey,
                target_binding_key: TargetBindingId,
                misfire_policy: Enum<MisfirePolicy>,
                overlap_policy: Enum<OverlapPolicy>,
                missing_target_policy: Enum<MissingTargetPolicy>,
                planning_horizon_days: u64,
                planning_horizon_occurrences: u64,
                at_utc_ms: u64,
            },
            UpdatePlanningConfig { planning_horizon_days: u64, planning_horizon_occurrences: u64 },
            RecordPlanningWindow {
                planning_cursor_utc_ms: u64,
                next_occurrence_ordinal: u64,
            },
            SyncTargetSnapshot { target_binding_key: TargetBindingId },
            Pause { at_utc_ms: u64 },
            Resume { at_utc_ms: u64 },
            Delete { at_utc_ms: u64 },
            // Reciprocal ack (wave-d D-f): OccurrenceLifecycleMachine
            // reports back the occurrence_id it superseded along with
            // the revision that requested the supersession. The schedule
            // side records the ack so the SupersedePendingOccurrences
            // route has an observable completion signal.
            ConfirmOccurrencesSuperseded { occurrence_id: OccurrenceId, superseding_revision: u64 },
            // The schedule follows its target: the target stopped taking
            // deliveries for now, or takes them again. Both are accepted in
            // every phase and change nothing where they have nothing to do,
            // so the owner of the target's lifecycle sends them without
            // reading the schedule's phase first, and sends them again
            // after a crash. Appended last: no existing input's
            // discriminant moves.
            PauseForTarget { at_utc_ms: u64 },
            ResumeForTarget { at_utc_ms: u64 },
            // The schedule's trigger can yield no further due time and every
            // occurrence of its revision is terminal: the planner observed
            // both and reports the schedule spent. Accepted in every phase
            // and changes nothing where the schedule has already ended or is
            // Deleted, so the planner sends it again after a crash without
            // reading the schedule first. Appended last: no existing
            // input's discriminant moves.
            RecordSpent { at_utc_ms: u64 },
            // The schedule's expiry has passed: the planner observed the
            // time and reports it. The machine itself compares the time with
            // the expiry it holds, so a report that comes too early, or for
            // a schedule with no expiry, changes nothing. Accepted in every
            // phase and changes nothing where the schedule has already
            // ended or is Deleted, so the planner sends it again after a
            // crash without reading the schedule first. Appended last: no
            // existing input's discriminant moves.
            Expire { at_utc_ms: u64 },
            // The schedule's expiry as its author sets, moves or removes
            // it (none removes it). It is the companion of Create and of
            // Revise, which keep their released members: the caller of a
            // create or an update that states an expiry applies this input
            // after the released one, under one hold of the machine and in
            // one write, so no stored schedule and no effect shows the
            // state between the two. The machine admits it only while the
            // revision has planned nothing (no planning cursor yet): once
            // a revision is in use its expiry changes only with a revise.
            // An ended schedule refuses it: the revise that redefines the
            // schedule clears the end first.
            // Appended last: no existing input's discriminant moves.
            SetExpiry { expires_at_utc_ms: Option<u64> },
            // The overdue choice as a caller names it: the newest only
            // (true) or each (false). The companion of Create and of
            // Revise in the same way as SetExpiry, and admitted like it
            // only while the revision has planned nothing. The machine
            // refuses the newest only beside a misfire policy that does
            // not catch up.
            // Appended last: no existing input's discriminant moves.
            ChooseOverdue { latest_only: bool },
            // The schedule's host was told that the schedule expired: the
            // planner reports the telling done. The machine admits it once,
            // for a schedule that ended as expired, at a time at or after
            // that end. Appended last: no existing input's discriminant
            // moves.
            RecordExpiryTold { at_utc_ms: u64 },
            // Asked inside the delete transaction, over the exact inspected
            // schedule and the store's complete occurrence census.
            PermitWaitTimerRetirement {
                settled: bool,
                has_pending: bool,
                has_claimed: bool,
                has_dispatching: bool,
                has_awaiting_completion: bool,
                has_ended: bool,
            },
        }

        effect ScheduleLifecycleEffect {
            EmitScheduleNotice { new_state: ScheduleLifecycleState, revision: u64 },
            // 0.7.2 D1 (disciplined shell inputs): this effect's sweep covers
            // ALL outstanding (non-terminal) occurrences of the schedule —
            // Pending AND driver-claimed in-flight ones (Claimed /
            // Dispatching / AwaitingCompletion). A revision-affecting commit
            // (Revise*, Delete*) revokes in-flight claims by superseding them
            // through the occurrence authority's typed Supersede transition
            // at commit time, so delete never leaves the driver holding a
            // claim whose completion inputs get guard-rejected; late
            // resolutions land as typed late-arrival facts on the occurrence
            // machine. Each swept occurrence acks back via
            // OccurrencesSuperseded → ConfirmOccurrencesSuperseded into
            // `superseded_ack_ids`, which is the machine-owned account of the
            // claims this commit revoked. (Effect name predates the broadened
            // sweep — "Pending" reads historically; kept because the effect is
            // routed in compositions.rs and a rename buys no semantics.)
            SupersedePendingOccurrences { superseding_revision: u64, at_utc_ms: u64 },
            PlanningWindowRecorded { planning_cursor_utc_ms: u64, next_occurrence_ordinal: u64 },
        }

        invariant revision_is_positive {
            self.revision > 0
        }

        invariant deleted_has_no_planning_cursor {
            self.lifecycle_phase != Phase::Deleted || self.planning_cursor_utc_ms == None
        }

        invariant paused_for_target_only_while_paused {
            self.paused_for_target == false || self.lifecycle_phase == Phase::Paused
        }

        invariant planning_cursor_requires_occurrence_progress {
            self.planning_cursor_utc_ms == None || self.next_occurrence_ordinal > 0
        }

        invariant ended_reason_and_time_are_set_together {
            (self.ended_reason == None && self.ended_at_utc_ms == None)
                || (self.ended_reason != None && self.ended_at_utc_ms != None)
        }

        invariant deleted_is_not_ended {
            self.lifecycle_phase != Phase::Deleted || self.ended_reason == None
        }

        invariant expired_only_at_or_after_its_expiry {
            self.ended_reason != Some(ScheduleEndReason::Expired)
                || (self.expires_at_utc_ms != None
                    && self.ended_at_utc_ms != None
                    && self.expires_at_utc_ms.get("value") <= self.ended_at_utc_ms.get("value"))
        }

        invariant expiry_told_only_after_expiry {
            self.expiry_told == false || self.ended_reason == Some(ScheduleEndReason::Expired)
        }

        invariant latest_only_only_under_catch_up_within {
            self.overdue_latest_only == false
                || self.misfire_policy == MisfirePolicy::CatchUpWithin
        }

        // A post-commit return/log projection, not a replayable external
        // effect. The committed Schedule row is the authority.
        disposition EmitScheduleNotice => local seam SurfaceResultAlignment,
        disposition SupersedePendingOccurrences => routed [OccurrenceLifecycleMachine] seam NoOwnerRealization,
        disposition PlanningWindowRecorded => local seam NoOwnerRealization,

        // --- Create (only from Active, self-loop) ---

        transition CreateSchedule {
            on input Create {
                schedule_id,
                trigger_key,
                target_binding_key,
                misfire_policy,
                overlap_policy,
                missing_target_policy,
                planning_horizon_days,
                planning_horizon_occurrences
            }
            guard { self.lifecycle_phase == Phase::Active }
            update {
                // A create starts the definition: no expiry, and each
                // overdue occurrence fires. An expiry and a named choice
                // arrive by SetExpiry and ChooseOverdue.
                self.expires_at_utc_ms = None;
                self.overdue_latest_only = false;
                // A create defines the schedule, as a revise redefines it:
                // an end recorded under an earlier definition is not the
                // end of this one.
                self.ended_reason = None;
                self.ended_at_utc_ms = None;
                self.expiry_told = false;
                self.schedule_id = schedule_id;
                self.trigger_key = trigger_key;
                self.target_binding_key = target_binding_key;
                self.misfire_policy = misfire_policy;
                self.overlap_policy = overlap_policy;
                self.missing_target_policy = missing_target_policy;
                if planning_horizon_days != None {
                    self.planning_horizon_days = planning_horizon_days.get("value");
                }
                if planning_horizon_occurrences != None {
                    self.planning_horizon_occurrences = planning_horizon_occurrences.get("value");
                }
            }
            to Active
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
        }

        // --- Revise (per-phase, bumps revision) ---
        //
        // A revise supersedes at its new revision, so every acknowledgement
        // recorded so far answers an earlier one: the update drops them all
        // before this supersession's acknowledgements arrive.

        transition ReviseActive {
            on input Revise {
                trigger_key,
                target_binding_key,
                misfire_policy,
                overlap_policy,
                missing_target_policy,
                planning_horizon_days,
                planning_horizon_occurrences,
                at_utc_ms
            }
            guard { self.lifecycle_phase == Phase::Active }
            update {
                self.trigger_key = trigger_key;
                self.target_binding_key = target_binding_key;
                self.misfire_policy = misfire_policy;
                self.overlap_policy = overlap_policy;
                self.missing_target_policy = missing_target_policy;
                self.planning_horizon_days = planning_horizon_days;
                self.planning_horizon_occurrences = planning_horizon_occurrences;
                self.revision += 1;
                self.planning_cursor_utc_ms = None;
                self.superseded_ack_ids = EmptySet;
                // A redefinition gives the schedule a trigger again.
                self.ended_reason = None;
                self.ended_at_utc_ms = None;
                self.expiry_told = false;
                // The expiry stays what the schedule has: SetExpiry moves
                // or removes it. The overdue choice stays too, unless the
                // policy the schedule is given does not catch up: the
                // newest only is a choice among the occurrences a catch-up
                // window holds, so it is given up with the window. A named
                // choice arrives by ChooseOverdue.
                if misfire_policy != MisfirePolicy::CatchUpWithin {
                    self.overdue_latest_only = false;
                }
            }
            to Active
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
            emit SupersedePendingOccurrences { superseding_revision: self.revision, at_utc_ms: at_utc_ms }
        }

        transition RevisePaused {
            on input Revise {
                trigger_key,
                target_binding_key,
                misfire_policy,
                overlap_policy,
                missing_target_policy,
                planning_horizon_days,
                planning_horizon_occurrences,
                at_utc_ms
            }
            guard { self.lifecycle_phase == Phase::Paused }
            update {
                // A pause for the target was for the target the schedule
                // had. The key is the whole target binding (whom the
                // schedule names and what it sends), so a revise that
                // changes either moves it: the schedule stays Paused and
                // the pause is the reviser's own, and nothing that follows
                // the old or the new target resumes it.
                if target_binding_key != self.target_binding_key {
                    self.paused_for_target = false;
                }
                self.trigger_key = trigger_key;
                self.target_binding_key = target_binding_key;
                self.misfire_policy = misfire_policy;
                self.overlap_policy = overlap_policy;
                self.missing_target_policy = missing_target_policy;
                self.planning_horizon_days = planning_horizon_days;
                self.planning_horizon_occurrences = planning_horizon_occurrences;
                self.revision += 1;
                self.planning_cursor_utc_ms = None;
                self.superseded_ack_ids = EmptySet;
                // A redefinition gives the schedule a trigger again.
                self.ended_reason = None;
                self.ended_at_utc_ms = None;
                self.expiry_told = false;
                // The expiry stays what the schedule has: SetExpiry moves
                // or removes it. The overdue choice stays too, unless the
                // policy the schedule is given does not catch up: the
                // newest only is a choice among the occurrences a catch-up
                // window holds, so it is given up with the window. A named
                // choice arrives by ChooseOverdue.
                if misfire_policy != MisfirePolicy::CatchUpWithin {
                    self.overdue_latest_only = false;
                }
            }
            to Paused
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
            emit SupersedePendingOccurrences { superseding_revision: self.revision, at_utc_ms: at_utc_ms }
        }

        // --- Planning config update ---

        transition UpdatePlanningConfigActive {
            on input UpdatePlanningConfig { planning_horizon_days, planning_horizon_occurrences }
            guard { self.lifecycle_phase == Phase::Active }
            update {
                self.planning_horizon_days = planning_horizon_days;
                self.planning_horizon_occurrences = planning_horizon_occurrences;
            }
            to Active
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
        }

        transition UpdatePlanningConfigPaused {
            on input UpdatePlanningConfig { planning_horizon_days, planning_horizon_occurrences }
            guard { self.lifecycle_phase == Phase::Paused }
            update {
                self.planning_horizon_days = planning_horizon_days;
                self.planning_horizon_occurrences = planning_horizon_occurrences;
            }
            to Paused
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
        }

        // --- Record planning window (per-phase, with guard) ---

        transition RecordPlanningWindowActive {
            on input RecordPlanningWindow { planning_cursor_utc_ms, next_occurrence_ordinal }
            guard "planning_window_advances_ordinal" { self.lifecycle_phase == Phase::Active && next_occurrence_ordinal > 0 }
            // Machine-owned convergence invariant (ask 22): planning is
            // MONOTONE. A replan that does not advance the cursor is the
            // regeneration-runaway shape (re-planning an already-covered
            // due); the machine refuses it, so even a future planner or
            // representation bug converges as a visible per-tick refill
            // fault instead of generating occurrences unboundedly.
            guard "planning_cursor_advances" {
                self.planning_cursor_utc_ms == None
                || planning_cursor_utc_ms > self.planning_cursor_utc_ms.get("value")
            }
            update {
                self.planning_cursor_utc_ms = Some(planning_cursor_utc_ms);
                self.next_occurrence_ordinal = next_occurrence_ordinal;
            }
            to Active
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
            emit PlanningWindowRecorded { planning_cursor_utc_ms: planning_cursor_utc_ms, next_occurrence_ordinal: next_occurrence_ordinal }
        }

        // NB: no `RecordPlanningWindowPaused` — planning only advances while
        // the schedule is Active. Paused schedules MUST reject
        // `RecordPlanningWindow` as an invalid transition; this closes the
        // race where a driver tick could race with `Pause` and silently
        // advance the planning cursor against a paused schedule.

        // --- Target snapshot sync ---
        //
        // Materialized on-demand sessions update the schedule target binding
        // without revising schedule authoring intent. The generated authority
        // owns that target binding key before the shell persists the full
        // target snapshot.

        transition SyncTargetSnapshotActive {
            on input SyncTargetSnapshot { target_binding_key }
            guard { self.lifecycle_phase == Phase::Active }
            update {
                self.target_binding_key = target_binding_key;
            }
            to Active
        }

        transition SyncTargetSnapshotPaused {
            on input SyncTargetSnapshot { target_binding_key }
            guard { self.lifecycle_phase == Phase::Paused }
            update {
                // A snapshot sync records the key of the binding the
                // schedule already has, as it was materialized (a session
                // bound on demand): the same target, so a pause for the
                // target stays the target's. Only a revise gives a
                // schedule another target (RevisePaused).
                self.target_binding_key = target_binding_key;
            }
            to Paused
        }

        // --- Pause / Resume (from Active or Paused) ---
        //
        // 0.7.2 D1: pause deliberately emits NO supersession. Pause is
        // resumable: pre-dispatch claims are frozen and released through the
        // existing machine-owned reconcile path (the occurrence authority's
        // ClaimedDispatchDisposition::Frozen verdict →
        // ReleaseLeaseForPausedSchedule typed transition), and in-flight
        // dispatched deliveries legitimately complete under a paused schedule
        // (the completion-supersession classification treats Paused as
        // Proceed). A late resolution of a claim that was released (and
        // possibly reclaimed) is screened by the store's claim-evidence check
        // and fed back as the occurrence authority's
        // ClassifyStaleCompletionArrival typed fact — never a silent drop,
        // never an ERROR.

        // A pause somebody asks for by name is theirs: a schedule that was
        // paused for its target stays paused when the target takes
        // deliveries again. A resume asked for by name ends either pause.

        transition PauseActiveOrPaused {
            on input Pause { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Active || self.lifecycle_phase == Phase::Paused }
            update {
                self.paused_for_target = false;
            }
            to Paused
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
        }

        transition ResumeActiveOrPaused {
            on input Resume { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Active || self.lifecycle_phase == Phase::Paused }
            update {
                self.paused_for_target = false;
            }
            to Active
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
        }

        // Keep an executing timer even after the last wake was paid. A
        // timer with no stored wait may precede its opening commit. Require
        // positive evidence that this revision ran to a terminal phase.
        transition PermitWaitTimerRetirement {
            per_phase [Active, Paused]
            on input PermitWaitTimerRetirement {
                settled, has_pending, has_claimed, has_dispatching,
                has_awaiting_completion, has_ended
            }
            guard "not_running" { !has_dispatching && !has_awaiting_completion }
            guard "released_or_spent_orphan" {
                settled || (has_ended && !has_pending && !has_claimed)
            }
            update {}
            to Active
        }

        // --- Delete (per-phase, bumps revision) ---
        //
        // Delete supersedes like a revise: it drops every recorded
        // acknowledgement, all of them of earlier revisions, and records its
        // own supersession's acknowledgements, which arrive in Deleted.

        transition DeleteActive {
            on input Delete { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Active }
            update {
                self.revision += 1;
                self.planning_cursor_utc_ms = None;
                self.superseded_ack_ids = EmptySet;
                // A tombstone is not an ended schedule.
                self.ended_reason = None;
                self.ended_at_utc_ms = None;
                self.expiry_told = false;
            }
            to Deleted
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
            emit SupersedePendingOccurrences { superseding_revision: self.revision, at_utc_ms: at_utc_ms }
        }

        transition DeletePaused {
            on input Delete { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Paused }
            update {
                self.revision += 1;
                self.planning_cursor_utc_ms = None;
                self.superseded_ack_ids = EmptySet;
                self.paused_for_target = false;
                // A tombstone is not an ended schedule.
                self.ended_reason = None;
                self.ended_at_utc_ms = None;
                self.expiry_told = false;
            }
            to Deleted
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
            emit SupersedePendingOccurrences { superseding_revision: self.revision, at_utc_ms: at_utc_ms }
        }

        // Idempotent no-op: Delete applied to an already-Deleted schedule
        // leaves state unchanged and emits zero effects. Without this the
        // authority would return NoMatchingTransition and shell callers
        // would be forced to re-derive the phase before firing Delete.
        transition DeleteDeleted {
            on input Delete { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Deleted }
            update {}
            to Deleted
        }

        // --- Reciprocal ack (wave-d D-f) ---
        //
        // The occurrence authority absorbs Supersede and reports its own
        // occurrence_id back to the schedule. We accept the ack in every
        // phase — a revision-affecting transition (Revise*, Delete*) can
        // leave the schedule in Deleted while acks are still arriving,
        // and the acks must land regardless of the schedule's onward
        // trajectory.
        //
        // Bounded retention: an ack is recorded only when it answers the
        // latest supersession (`superseding_revision == revision`). Any other
        // ack is accepted in every phase and changes nothing, so it keeps
        // the answer it always had (accepted, no effect) without growing the
        // set: a late ack of an earlier supersession, whose id a later Revise*
        // or Delete* dropped, and an ack of a revision the schedule never
        // reached. A repeated ack of the latest supersession re-inserts an id
        // already recorded.

        transition ConfirmOccurrencesSupersededActive {
            on input ConfirmOccurrencesSuperseded { occurrence_id, superseding_revision }
            guard { self.lifecycle_phase == Phase::Active }
            update {
                if superseding_revision == self.revision {
                    self.superseded_ack_ids.insert(occurrence_id);
                }
            }
            to Active
        }

        transition ConfirmOccurrencesSupersededPaused {
            on input ConfirmOccurrencesSuperseded { occurrence_id, superseding_revision }
            guard { self.lifecycle_phase == Phase::Paused }
            update {
                if superseding_revision == self.revision {
                    self.superseded_ack_ids.insert(occurrence_id);
                }
            }
            to Paused
        }

        transition ConfirmOccurrencesSupersededDeleted {
            on input ConfirmOccurrencesSuperseded { occurrence_id, superseding_revision }
            guard { self.lifecycle_phase == Phase::Deleted }
            update {
                if superseding_revision == self.revision {
                    self.superseded_ack_ids.insert(occurrence_id);
                }
            }
            to Deleted
        }

        // --- Pause / Resume that follow the target ---
        //
        // PauseForTarget pauses an Active schedule and marks the pause as
        // its target's. A schedule that is already Paused keeps the pause
        // it has: somebody's own pause stays theirs, and a pause for the
        // target stays one. Like Pause it emits no supersession.
        //
        // ResumeForTarget resumes exactly the schedules paused for their
        // target. A schedule paused by name, an Active one and a Deleted
        // one are left as they are.

        transition PauseForTargetActive {
            on input PauseForTarget { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Active }
            update {
                self.paused_for_target = true;
            }
            to Paused
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
        }

        transition PauseForTargetPaused {
            on input PauseForTarget { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Paused }
            update {}
            to Paused
        }

        transition PauseForTargetDeleted {
            on input PauseForTarget { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Deleted }
            update {}
            to Deleted
        }

        transition ResumeForTargetPausedForTarget {
            on input ResumeForTarget { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Paused && self.paused_for_target == true }
            update {
                self.paused_for_target = false;
            }
            to Active
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
        }

        transition ResumeForTargetPausedByName {
            on input ResumeForTarget { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Paused && self.paused_for_target == false }
            update {}
            to Paused
        }

        transition ResumeForTargetActive {
            on input ResumeForTarget { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Active }
            update {}
            to Active
        }

        transition ResumeForTargetDeleted {
            on input ResumeForTarget { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Deleted }
            update {}
            to Deleted
        }

        // --- The end of a schedule whose trigger is used up ---
        //
        // RecordSpent ends an Active or a Paused schedule that has not
        // ended: it records the reason and the time and leaves the phase as
        // it is, so a spent schedule that was paused is still paused, and a
        // resume by name or for its target finds it ended. A schedule that
        // has already ended keeps the end it has (its reason and its time),
        // and a Deleted one is left as it is: both change nothing and say
        // nothing, so the report can be made again. It emits no
        // supersession: every occurrence of the revision is terminal
        // already.

        transition RecordSpentActive {
            on input RecordSpent { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Active && self.ended_reason == None }
            update {
                self.ended_reason = Some(ScheduleEndReason::Spent);
                self.ended_at_utc_ms = Some(at_utc_ms);
            }
            to Active
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
        }

        transition RecordSpentPaused {
            on input RecordSpent { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Paused && self.ended_reason == None }
            update {
                self.ended_reason = Some(ScheduleEndReason::Spent);
                self.ended_at_utc_ms = Some(at_utc_ms);
            }
            to Paused
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
        }

        transition RecordSpentActiveEnded {
            on input RecordSpent { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Active && self.ended_reason != None }
            update {}
            to Active
        }

        transition RecordSpentPausedEnded {
            on input RecordSpent { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Paused && self.ended_reason != None }
            update {}
            to Paused
        }

        transition RecordSpentDeleted {
            on input RecordSpent { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Deleted }
            update {}
            to Deleted
        }

        // --- The end of a schedule whose expiry has passed ---
        //
        // Expire ends an Active or a Paused schedule that has not ended and
        // whose expiry is at or before the reported time: it records the
        // reason and the time and leaves the phase as it is, as RecordSpent
        // does. The comparison is the machine's own. A report before the
        // expiry, or for a schedule that has none, changes nothing; so does
        // one for a schedule that has already ended (it keeps the end it
        // has) or is Deleted. It emits no supersession: an occurrence due at
        // or before the expiry still fires, and none is planned after it.

        transition ExpireActive {
            on input Expire { at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Active
                && self.ended_reason == None
                && self.expires_at_utc_ms != None
                && self.expires_at_utc_ms.get("value") <= at_utc_ms
            }
            update {
                self.ended_reason = Some(ScheduleEndReason::Expired);
                self.ended_at_utc_ms = Some(at_utc_ms);
            }
            to Active
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
        }

        transition ExpirePaused {
            on input Expire { at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Paused
                && self.ended_reason == None
                && self.expires_at_utc_ms != None
                && self.expires_at_utc_ms.get("value") <= at_utc_ms
            }
            update {
                self.ended_reason = Some(ScheduleEndReason::Expired);
                self.ended_at_utc_ms = Some(at_utc_ms);
            }
            to Paused
            emit EmitScheduleNotice { new_state: self.lifecycle_phase, revision: self.revision }
        }

        transition ExpireActiveNoExpiry {
            on input Expire { at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Active
                && self.ended_reason == None
                && self.expires_at_utc_ms == None
            }
            update {}
            to Active
        }

        transition ExpirePausedNoExpiry {
            on input Expire { at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Paused
                && self.ended_reason == None
                && self.expires_at_utc_ms == None
            }
            update {}
            to Paused
        }

        transition ExpireActiveBeforeExpiry {
            on input Expire { at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Active
                && self.ended_reason == None
                && self.expires_at_utc_ms != None
                && at_utc_ms < self.expires_at_utc_ms.get("value")
            }
            update {}
            to Active
        }

        transition ExpirePausedBeforeExpiry {
            on input Expire { at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Paused
                && self.ended_reason == None
                && self.expires_at_utc_ms != None
                && at_utc_ms < self.expires_at_utc_ms.get("value")
            }
            update {}
            to Paused
        }

        transition ExpireActiveEnded {
            on input Expire { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Active && self.ended_reason != None }
            update {}
            to Active
        }

        transition ExpirePausedEnded {
            on input Expire { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Paused && self.ended_reason != None }
            update {}
            to Paused
        }

        transition ExpireDeleted {
            on input Expire { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Deleted }
            update {}
            to Deleted
        }

        // --- The expiry and the overdue choice (appended inputs) ---
        //
        // Create and Revise keep their released members. What a create or
        // an update states beyond them arrives here, applied by the same
        // caller act after the released input. Neither says anything to
        // the outside: the released input's notice is the act's notice.
        // Both belong to a revision's definition, so the machine admits
        // them only while the revision has planned nothing: a create
        // starts with no planning cursor and a revise clears it, and the
        // first recorded planning window closes the definition.
        // This is NOT exact adjacency to the create or the revise: a
        // revision that has not planned yet (a paused schedule, a trigger
        // outside the horizon) still admits them later. The machine holds
        // no fact that marks the step right after a create or a revise;
        // the caller's one act keeps the inputs together until then.
        // A schedule that has ended refuses a new expiry (the revise that
        // redefines it clears the end first), so an end as expired always
        // stands on the expiry it was judged by.

        transition SetExpiryActive {
            on input SetExpiry { expires_at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Active
                    && self.ended_reason == None
                    && self.planning_cursor_utc_ms == None
            }
            update {
                self.expires_at_utc_ms = expires_at_utc_ms;
            }
            to Active
        }

        transition SetExpiryPaused {
            on input SetExpiry { expires_at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Paused
                    && self.ended_reason == None
                    && self.planning_cursor_utc_ms == None
            }
            update {
                self.expires_at_utc_ms = expires_at_utc_ms;
            }
            to Paused
        }

        // The newest only is a choice among the occurrences a catch-up
        // window holds: a policy without one cannot carry it.
        transition ChooseOverdueActive {
            on input ChooseOverdue { latest_only }
            guard {
                self.lifecycle_phase == Phase::Active
                    && self.planning_cursor_utc_ms == None
                    && (latest_only == false
                        || self.misfire_policy == MisfirePolicy::CatchUpWithin)
            }
            update {
                self.overdue_latest_only = latest_only;
            }
            to Active
        }

        transition ChooseOverduePaused {
            on input ChooseOverdue { latest_only }
            guard {
                self.lifecycle_phase == Phase::Paused
                    && self.planning_cursor_utc_ms == None
                    && (latest_only == false
                        || self.misfire_policy == MisfirePolicy::CatchUpWithin)
            }
            update {
                self.overdue_latest_only = latest_only;
            }
            to Paused
        }

        // The telling is recorded once, for a schedule that ended as
        // expired and has not been told of, at a time at or after its end.
        // A schedule that has not ended, one that ended as spent, one
        // already told of and a Deleted one refuse it, so the planner
        // reads the member first and a repeat changes nothing.
        transition RecordExpiryToldActive {
            on input RecordExpiryTold { at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Active
                    && self.ended_reason == Some(ScheduleEndReason::Expired)
                    && self.expiry_told == false
                    && self.ended_at_utc_ms != None
                    && self.ended_at_utc_ms.get("value") <= at_utc_ms
            }
            update {
                self.expiry_told = true;
            }
            to Active
        }

        transition RecordExpiryToldPaused {
            on input RecordExpiryTold { at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Paused
                    && self.ended_reason == Some(ScheduleEndReason::Expired)
                    && self.expiry_told == false
                    && self.ended_at_utc_ms != None
                    && self.ended_at_utc_ms.get("value") <= at_utc_ms
            }
            update {
                self.expiry_told = true;
            }
            to Paused
        }
    }
}

// Stub types
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MisfirePolicy {
    Skip,
    CatchUpWithin,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlapPolicy {
    AllowConcurrent,
    SkipIfRunning,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingTargetPolicy {
    MarkMisfired,
    Skip,
}
// Why a schedule has ended. A later reason is appended last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleEndReason {
    Spent,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleId(pub String);
impl<T: Into<String>> From<T> for ScheduleId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

// Opaque trigger handle. Replaces the prior reuse of `TargetBindingId` for
// the `trigger_key` field: trigger identity and target-binding identity are
// DIFFERENT semantic facts, and sharing one newtype across them re-creates
// the index-confusion the newtypes exist to prevent. The typed atom
// (`NamedTypeBinding::string("TriggerKey")`) is registered in `dsl/mod.rs`
// for both the schedule and occurrence machines.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct TriggerKey(pub String);
impl<T: Into<String>> From<T> for TriggerKey {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

// Opaque target-binding handle. Replaces the prior raw `String`
// `target_binding_key` schedule state field so the schedule authority owns a
// typed identifier rather than ferrying a bare string. The typed atom
// (`NamedTypeBinding::string("TargetBindingId")`) registered in `dsl/mod.rs`
// keeps schema emission consistent across the schedule and occurrence
// machines that share this binding key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct TargetBindingId(pub String);
impl<T: Into<String>> From<T> for TargetBindingId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

// Opaque claim-owner handle. The occurrence authority's `claimed_by` field is
// retyped from raw `Option<String>` to `Option<ClaimOwner>`; the newtype is
// declared here so both the schedule and occurrence DSL modules can reference
// the shared binding atom (`NamedTypeBinding::string("ClaimOwner")`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct ClaimOwner(pub String);
impl<T: Into<String>> From<T> for ClaimOwner {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

// Opaque delivery/receipt correlation handle. The occurrence authority's
// `delivery_correlation_id`/`last_receipt_correlation_id`/`runtime_outcome_key`
// fields are retyped from raw `Option<String>` to `Option<CorrelationId>`; the
// newtype is declared here so both DSL modules share the binding atom
// (`NamedTypeBinding::string("CorrelationId")`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct CorrelationId(pub String);
impl<T: Into<String>> From<T> for CorrelationId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

// OccurrenceId is defined alongside OccurrenceLifecycleMachine; redeclare
// locally so the schedule-lifecycle DSL macro can compile its generated
// struct. The typed atom (`NamedTypeBinding::string("OccurrenceId")`)
// registered in `dsl/mod.rs` keeps schema emission consistent with the
// occurrence side.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct OccurrenceId(pub String);
impl<T: Into<String>> From<T> for OccurrenceId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn delete_from_deleted_is_noop() {
        let mut auth = ScheduleLifecycleMachineAuthority::new();

        let first = ScheduleLifecycleMachineMutator::apply(
            &mut auth,
            ScheduleLifecycleInput::Delete { at_utc_ms: 100 },
        )
        .expect("first Delete from Active must succeed");
        assert_eq!(first.to_phase, ScheduleLifecycleState::Deleted);
        let revision_after_delete = auth.state().revision;
        let planning_after_delete = auth.state().planning_cursor_utc_ms;
        let ordinal_after_delete = auth.state().next_occurrence_ordinal;

        let second = ScheduleLifecycleMachineMutator::apply(
            &mut auth,
            ScheduleLifecycleInput::Delete { at_utc_ms: 200 },
        )
        .expect("Delete from Deleted must be idempotent, not a transition error");
        assert_eq!(second.from_phase, ScheduleLifecycleState::Deleted);
        assert_eq!(second.to_phase, ScheduleLifecycleState::Deleted);
        assert!(
            second.effects.is_empty(),
            "Delete from Deleted must emit zero effects, got {:?}",
            second.effects
        );
        assert_eq!(auth.state().revision, revision_after_delete);
        assert_eq!(auth.state().planning_cursor_utc_ms, planning_after_delete);
        assert_eq!(auth.state().next_occurrence_ordinal, ordinal_after_delete);
    }

    fn revise(auth: &mut ScheduleLifecycleMachineAuthority, at_utc_ms: u64) {
        ScheduleLifecycleMachineMutator::apply(
            auth,
            ScheduleLifecycleInput::Revise {
                trigger_key: "trigger-0".into(),
                target_binding_key: "target-0".into(),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                planning_horizon_days: 30,
                planning_horizon_occurrences: 64,
                at_utc_ms,
            },
        )
        .expect("Revise from Active or Paused must succeed");
    }

    fn confirm(
        auth: &mut ScheduleLifecycleMachineAuthority,
        occurrence_id: &str,
        superseding_revision: u64,
    ) -> ScheduleLifecycleMachineTransition {
        ScheduleLifecycleMachineMutator::apply(
            auth,
            ScheduleLifecycleInput::ConfirmOccurrencesSuperseded {
                occurrence_id: occurrence_id.into(),
                superseding_revision,
            },
        )
        .expect("ConfirmOccurrencesSuperseded is accepted in every phase")
    }

    fn follow(
        auth: &mut ScheduleLifecycleMachineAuthority,
        input: ScheduleLifecycleInput,
    ) -> ScheduleLifecycleMachineTransition {
        ScheduleLifecycleMachineMutator::apply(auth, input)
            .expect("an input that follows the target or is asked by name is accepted")
    }

    fn says_phase(transition: &ScheduleLifecycleMachineTransition, phase: ScheduleLifecycleState) {
        assert!(
            matches!(
                transition.effects.as_slice(),
                [ScheduleLifecycleEffect::EmitScheduleNotice { new_state, .. }] if *new_state == phase
            ),
            "one notice of {phase:?}, got {:?}",
            transition.effects
        );
    }

    /// PauseForTarget pauses an Active schedule and marks the pause as its
    /// target's; sent again it changes nothing and says nothing.
    #[test]
    fn pause_for_target_pauses_an_active_schedule_for_its_target() {
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        let paused = follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 1 },
        );
        assert_eq!(paused.from_phase, ScheduleLifecycleState::Active);
        assert_eq!(paused.to_phase, ScheduleLifecycleState::Paused);
        says_phase(&paused, ScheduleLifecycleState::Paused);
        assert!(auth.state().paused_for_target);
        assert_eq!(auth.state().revision, 1, "a pause is no revision");

        let again = follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 2 },
        );
        assert_eq!(again.to_phase, ScheduleLifecycleState::Paused);
        assert!(again.effects.is_empty(), "{:?}", again.effects);
        assert!(auth.state().paused_for_target);
    }

    /// A schedule somebody paused by name keeps that pause: PauseForTarget
    /// changes nothing of it, and ResumeForTarget does not resume it.
    #[test]
    fn a_pause_asked_by_name_is_not_the_targets() {
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        follow(&mut auth, ScheduleLifecycleInput::Pause { at_utc_ms: 1 });
        let followed = follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 2 },
        );
        assert_eq!(followed.to_phase, ScheduleLifecycleState::Paused);
        assert!(followed.effects.is_empty(), "{:?}", followed.effects);
        assert!(!auth.state().paused_for_target);

        let resumed = follow(
            &mut auth,
            ScheduleLifecycleInput::ResumeForTarget { at_utc_ms: 3 },
        );
        assert_eq!(resumed.to_phase, ScheduleLifecycleState::Paused);
        assert!(resumed.effects.is_empty(), "{:?}", resumed.effects);
        assert_eq!(auth.state().lifecycle_phase, ScheduleLifecycleState::Paused);
    }

    /// ResumeForTarget resumes exactly a schedule paused for its target, and
    /// changes nothing of an Active one.
    #[test]
    fn resume_for_target_resumes_a_schedule_paused_for_its_target() {
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 1 },
        );
        let resumed = follow(
            &mut auth,
            ScheduleLifecycleInput::ResumeForTarget { at_utc_ms: 2 },
        );
        assert_eq!(resumed.from_phase, ScheduleLifecycleState::Paused);
        assert_eq!(resumed.to_phase, ScheduleLifecycleState::Active);
        says_phase(&resumed, ScheduleLifecycleState::Active);
        assert!(!auth.state().paused_for_target);

        let again = follow(
            &mut auth,
            ScheduleLifecycleInput::ResumeForTarget { at_utc_ms: 3 },
        );
        assert_eq!(again.to_phase, ScheduleLifecycleState::Active);
        assert!(again.effects.is_empty(), "{:?}", again.effects);
    }

    /// A pause or a resume asked by name takes over a schedule paused for
    /// its target: paused by name it stays paused when the target takes
    /// deliveries again, and resumed by name it is Active and no longer the
    /// target's.
    #[test]
    fn a_pause_or_a_resume_asked_by_name_takes_the_schedule_over() {
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 1 },
        );
        follow(&mut auth, ScheduleLifecycleInput::Pause { at_utc_ms: 2 });
        assert!(!auth.state().paused_for_target);
        let left = follow(
            &mut auth,
            ScheduleLifecycleInput::ResumeForTarget { at_utc_ms: 3 },
        );
        assert_eq!(left.to_phase, ScheduleLifecycleState::Paused);
        assert!(left.effects.is_empty(), "{:?}", left.effects);

        let mut auth = ScheduleLifecycleMachineAuthority::new();
        follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 1 },
        );
        let resumed = follow(&mut auth, ScheduleLifecycleInput::Resume { at_utc_ms: 2 });
        assert_eq!(resumed.to_phase, ScheduleLifecycleState::Active);
        assert!(!auth.state().paused_for_target);
        // The target stops again: the schedule follows it again.
        follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 3 },
        );
        assert!(auth.state().paused_for_target);
    }

    /// A revise keeps whose pause it is; a delete ends the pause with the
    /// schedule, and a Deleted schedule follows no target.
    #[test]
    fn a_revise_keeps_a_pause_for_the_target_and_a_delete_ends_it() {
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 1 },
        );
        revise(&mut auth, 2);
        assert_eq!(auth.state().lifecycle_phase, ScheduleLifecycleState::Paused);
        assert!(auth.state().paused_for_target);

        follow(&mut auth, ScheduleLifecycleInput::Delete { at_utc_ms: 3 });
        assert_eq!(
            auth.state().lifecycle_phase,
            ScheduleLifecycleState::Deleted
        );
        assert!(!auth.state().paused_for_target);
        let revision = auth.state().revision;
        for input in [
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 4 },
            ScheduleLifecycleInput::ResumeForTarget { at_utc_ms: 5 },
        ] {
            let left = follow(&mut auth, input);
            assert_eq!(left.to_phase, ScheduleLifecycleState::Deleted);
            assert!(left.effects.is_empty(), "{:?}", left.effects);
        }
        assert_eq!(auth.state().revision, revision);
        assert!(!auth.state().paused_for_target);
    }

    /// A revise that points a schedule paused for its target at another
    /// target ends that pause: the schedule stays Paused, as somebody's
    /// own, and neither target's return resumes it. A revise that keeps
    /// the target keeps the pause.
    #[test]
    fn a_revise_to_another_target_ends_a_pause_for_the_old_target() {
        let revise_to = |auth: &mut ScheduleLifecycleMachineAuthority, target: &str| {
            follow(
                auth,
                ScheduleLifecycleInput::Revise {
                    trigger_key: "trigger-0".into(),
                    target_binding_key: target.into(),
                    misfire_policy: MisfirePolicy::Skip,
                    overlap_policy: OverlapPolicy::SkipIfRunning,
                    missing_target_policy: MissingTargetPolicy::MarkMisfired,
                    planning_horizon_days: 30,
                    planning_horizon_occurrences: 64,
                    at_utc_ms: 2,
                },
            )
        };
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 1 },
        );
        let same = auth.state().target_binding_key.0.clone();
        revise_to(&mut auth, &same);
        assert!(auth.state().paused_for_target, "the same target keeps it");

        revise_to(&mut auth, "target-other");
        assert_eq!(auth.state().lifecycle_phase, ScheduleLifecycleState::Paused);
        assert!(!auth.state().paused_for_target);
        // The new target is stopped and returns: the schedule is not its.
        let paused = follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 3 },
        );
        assert!(paused.effects.is_empty(), "{:?}", paused.effects);
        let resumed = follow(
            &mut auth,
            ScheduleLifecycleInput::ResumeForTarget { at_utc_ms: 4 },
        );
        assert_eq!(resumed.to_phase, ScheduleLifecycleState::Paused);
        assert!(resumed.effects.is_empty(), "{:?}", resumed.effects);
    }

    /// The inputs that change a paused schedule without ending its pause
    /// keep whose pause it is: a planning config update, a target snapshot
    /// sync and a supersession acknowledgement.
    #[test]
    fn a_paused_schedules_other_inputs_keep_a_pause_for_the_target() {
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 1 },
        );
        let target = auth.state().target_binding_key.clone();
        let revision = auth.state().revision;
        for input in [
            ScheduleLifecycleInput::UpdatePlanningConfig {
                planning_horizon_days: 7,
                planning_horizon_occurrences: 8,
            },
            ScheduleLifecycleInput::SyncTargetSnapshot {
                target_binding_key: target,
            },
            ScheduleLifecycleInput::ConfirmOccurrencesSuperseded {
                occurrence_id: "occurrence-1".into(),
                superseding_revision: revision,
            },
        ] {
            let kept = follow(&mut auth, input.clone());
            assert_eq!(kept.to_phase, ScheduleLifecycleState::Paused, "{input:?}");
            assert!(auth.state().paused_for_target, "{input:?}");
        }
    }

    fn ack_ids(auth: &ScheduleLifecycleMachineAuthority) -> std::collections::BTreeSet<String> {
        auth.state()
            .superseded_ack_ids
            .iter()
            .map(|id| id.0.clone())
            .collect()
    }

    fn ids(values: &[&str]) -> std::collections::BTreeSet<String> {
        values.iter().map(ToString::to_string).collect()
    }

    /// Each revise supersedes at its new revision, and its acknowledgements
    /// replace the earlier supersessions': after any number of revises, from
    /// Active or Paused, the set holds only the latest supersession's ids.
    #[test]
    fn revise_keeps_only_the_latest_supersessions_acks() {
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        for round in 1..=6_u64 {
            if round == 4 {
                ScheduleLifecycleMachineMutator::apply(
                    &mut auth,
                    ScheduleLifecycleInput::Pause { at_utc_ms: 0 },
                )
                .expect("Pause from Active must succeed");
            }
            revise(&mut auth, round);
            assert!(
                auth.state().superseded_ack_ids.is_empty(),
                "revise {round} must drop every acknowledgement of an earlier revision, found {:?}",
                ack_ids(&auth)
            );
            let revision = auth.state().revision;
            let occurrence = format!("occurrence-{round}");
            confirm(&mut auth, &occurrence, revision);
            assert_eq!(
                ack_ids(&auth),
                ids(&[occurrence.as_str()]),
                "after revise {round} the set holds the latest supersession's acknowledgement only"
            );
        }
        assert_eq!(auth.state().lifecycle_phase, ScheduleLifecycleState::Paused);
    }

    /// An acknowledgement that does not answer the latest supersession (a late
    /// one of an earlier revision, whose id a later revise dropped, or one for
    /// a revision the schedule never reached) is accepted and changes nothing;
    /// a repeated acknowledgement of the latest supersession keeps its id.
    #[test]
    fn acks_that_do_not_answer_the_latest_supersession_are_idempotent_noops() {
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        revise(&mut auth, 1);
        confirm(&mut auth, "occurrence-a", 2);
        revise(&mut auth, 2);
        confirm(&mut auth, "occurrence-b", 3);
        revise(&mut auth, 3);
        confirm(&mut auth, "occurrence-c", 4);
        assert_eq!(auth.state().revision, 4);
        assert_eq!(ack_ids(&auth), ids(&["occurrence-c"]));
        let latest = auth.state().clone();

        for (occurrence, superseding_revision) in [
            // Two revisions back, its id dropped by the later revises.
            ("occurrence-a", 2),
            // One revision back.
            ("occurrence-b", 3),
            // Never recorded, from an earlier revision.
            ("occurrence-z", 1),
            // A revision the schedule never reached.
            ("occurrence-y", 5),
            // The latest supersession's own acknowledgement again.
            ("occurrence-c", 4),
        ] {
            let late = confirm(&mut auth, occurrence, superseding_revision);
            assert_eq!(late.from_phase, ScheduleLifecycleState::Active);
            assert_eq!(late.to_phase, ScheduleLifecycleState::Active);
            assert!(
                late.effects().is_empty(),
                "an acknowledgement emits nothing, got {:?}",
                late.effects()
            );
            assert_eq!(
                auth.state(),
                &latest,
                "acknowledgement of {occurrence} at revision {superseding_revision} must leave \
                 the latest supersession's set as it was"
            );
        }
    }

    /// Delete supersedes like a revise: it drops the earlier supersessions'
    /// ids and records its own acknowledgements, which a repeated delete keeps.
    #[test]
    fn delete_keeps_only_its_own_supersessions_acks() {
        for pause_first in [false, true] {
            let mut auth = ScheduleLifecycleMachineAuthority::new();
            revise(&mut auth, 1);
            confirm(&mut auth, "occurrence-a", 2);
            if pause_first {
                ScheduleLifecycleMachineMutator::apply(
                    &mut auth,
                    ScheduleLifecycleInput::Pause { at_utc_ms: 2 },
                )
                .expect("Pause from Active must succeed");
            }
            ScheduleLifecycleMachineMutator::apply(
                &mut auth,
                ScheduleLifecycleInput::Delete { at_utc_ms: 3 },
            )
            .expect("Delete from Active or Paused must succeed");
            assert_eq!(
                auth.state().lifecycle_phase,
                ScheduleLifecycleState::Deleted
            );
            assert!(
                auth.state().superseded_ack_ids.is_empty(),
                "delete (paused first: {pause_first}) must drop the revise's acknowledgements, found {:?}",
                ack_ids(&auth)
            );
            confirm(&mut auth, "occurrence-b", 3);
            confirm(&mut auth, "occurrence-a", 2);
            assert_eq!(ack_ids(&auth), ids(&["occurrence-b"]));

            let repeated = ScheduleLifecycleMachineMutator::apply(
                &mut auth,
                ScheduleLifecycleInput::Delete { at_utc_ms: 4 },
            )
            .expect("Delete from Deleted is the idempotent no-op");
            assert!(repeated.effects().is_empty());
            assert_eq!(
                ack_ids(&auth),
                ids(&["occurrence-b"]),
                "a repeated delete keeps the delete's own acknowledgements"
            );
        }
    }

    /// The telling of an expiry is recorded once, only for a schedule that
    /// ended as expired, only at or after that end, and in the phase the
    /// schedule is in. A schedule that has not ended, one that ended as
    /// spent and one already told of refuse it; a revise clears it with the
    /// end, so a redefined schedule that expires again is told of again.
    #[test]
    fn the_telling_of_an_expiry_is_recorded_once_and_cleared_with_the_end() {
        let told = |at_utc_ms: u64| ScheduleLifecycleInput::RecordExpiryTold { at_utc_ms };
        let refused = |auth: &mut ScheduleLifecycleMachineAuthority, at_utc_ms: u64| {
            let before = auth.state().clone();
            assert!(matches!(
                ScheduleLifecycleMachineMutator::apply(auth, told(at_utc_ms)),
                Err(ScheduleLifecycleMachineTransitionError::GuardRejected { .. })
            ));
            assert_eq!(auth.state(), &before, "a refused telling changes nothing");
        };
        for pause_first in [false, true] {
            let mut auth = ScheduleLifecycleMachineAuthority::new();
            if pause_first {
                follow(&mut auth, ScheduleLifecycleInput::Pause { at_utc_ms: 1 });
            }
            let phase = auth.state().lifecycle_phase;
            assert!(!auth.state().expiry_told);

            // Not ended: refused.
            refused(&mut auth, 5);

            revise(&mut auth, 6);
            follow(
                &mut auth,
                ScheduleLifecycleInput::SetExpiry {
                    expires_at_utc_ms: Some(10),
                },
            );
            follow(&mut auth, ScheduleLifecycleInput::Expire { at_utc_ms: 12 });
            assert_eq!(auth.state().ended_reason, Some(ScheduleEndReason::Expired));
            assert!(!auth.state().expiry_told, "the end itself tells nobody");

            // Before the end's own time: refused.
            refused(&mut auth, 11);

            let recorded = follow(&mut auth, told(12));
            assert_eq!(recorded.to_phase, phase);
            assert!(recorded.effects.is_empty(), "the record announces nothing");
            assert!(auth.state().expiry_told);
            assert_eq!(auth.state().ended_reason, Some(ScheduleEndReason::Expired));

            // Once only.
            refused(&mut auth, 20);

            // A revise clears the end and the telling with it; the schedule
            // can expire and be told of again.
            revise(&mut auth, 30);
            assert_eq!(auth.state().ended_reason, None);
            assert!(!auth.state().expiry_told);
            follow(&mut auth, ScheduleLifecycleInput::Expire { at_utc_ms: 31 });
            follow(&mut auth, told(31));
            assert!(auth.state().expiry_told);
        }

        // A schedule that ended as spent owes no telling.
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        follow(
            &mut auth,
            ScheduleLifecycleInput::RecordSpent { at_utc_ms: 3 },
        );
        assert_eq!(auth.state().ended_reason, Some(ScheduleEndReason::Spent));
        refused(&mut auth, 4);
    }

    /// Expire ends a schedule only at or after the expiry it holds. A report
    /// for a schedule with no expiry or before its expiry changes nothing,
    /// and an end already recorded is kept (by a later Expire and by a later
    /// RecordSpent). The expiry arrives by SetExpiry alone: a revise keeps
    /// it and clears the end, and an ended schedule refuses a new expiry
    /// until that revise. The comparison is the machine's own.
    #[test]
    fn expire_ends_a_schedule_only_at_or_after_the_expiry_it_holds() {
        let set_expiry = |expires_at_utc_ms: Option<u64>| ScheduleLifecycleInput::SetExpiry {
            expires_at_utc_ms,
        };
        for pause_first in [false, true] {
            let mut auth = ScheduleLifecycleMachineAuthority::new();
            if pause_first {
                follow(&mut auth, ScheduleLifecycleInput::Pause { at_utc_ms: 1 });
            }
            let phase = auth.state().lifecycle_phase;

            // No expiry: a report changes nothing and says nothing.
            let none = follow(&mut auth, ScheduleLifecycleInput::Expire { at_utc_ms: 5 });
            assert!(none.effects.is_empty(), "paused: {pause_first}");
            assert_eq!(auth.state().ended_reason, None);

            // The expiry is set after the revise it belongs to. It says
            // nothing and keeps the revision: the revise is the act's notice.
            revise(&mut auth, 6);
            let revision = auth.state().revision;
            let set = follow(&mut auth, set_expiry(Some(10)));
            assert!(set.effects.is_empty(), "paused: {pause_first}");
            assert_eq!(set.to_phase, phase);
            assert_eq!(auth.state().expires_at_utc_ms, Some(10));
            assert_eq!(auth.state().revision, revision);

            // Before the expiry: nothing.
            let early = follow(&mut auth, ScheduleLifecycleInput::Expire { at_utc_ms: 9 });
            assert!(early.effects.is_empty(), "paused: {pause_first}");
            assert_eq!(auth.state().ended_reason, None);

            // At the expiry: ended as expired, the phase kept.
            let ended = follow(&mut auth, ScheduleLifecycleInput::Expire { at_utc_ms: 10 });
            assert_eq!(ended.to_phase, phase);
            says_phase(&ended, phase);
            assert_eq!(auth.state().ended_reason, Some(ScheduleEndReason::Expired));
            assert_eq!(auth.state().ended_at_utc_ms, Some(10));

            // An end already recorded is kept.
            for again in [
                ScheduleLifecycleInput::Expire { at_utc_ms: 20 },
                ScheduleLifecycleInput::RecordSpent { at_utc_ms: 30 },
            ] {
                let kept = follow(&mut auth, again.clone());
                assert!(kept.effects.is_empty(), "{again:?}");
                assert_eq!(auth.state().ended_reason, Some(ScheduleEndReason::Expired));
                assert_eq!(auth.state().ended_at_utc_ms, Some(10));
            }

            // An ended schedule refuses a new expiry and keeps what it has:
            // the revise that redefines it comes first.
            let ended_state = auth.state().clone();
            for expiry in [None, Some(50)] {
                assert!(
                    matches!(
                        ScheduleLifecycleMachineMutator::apply(&mut auth, set_expiry(expiry)),
                        Err(ScheduleLifecycleMachineTransitionError::GuardRejected { .. })
                    ),
                    "paused: {pause_first}"
                );
                assert_eq!(auth.state(), &ended_state);
            }

            // A revise clears the end and keeps the expiry; SetExpiry then
            // moves it or removes it.
            revise(&mut auth, 40);
            assert_eq!(auth.state().expires_at_utc_ms, Some(10));
            assert_eq!(auth.state().ended_reason, None);
            assert_eq!(auth.state().ended_at_utc_ms, None);
            follow(&mut auth, set_expiry(Some(50)));
            assert_eq!(auth.state().expires_at_utc_ms, Some(50));
            follow(&mut auth, set_expiry(None));
            assert_eq!(auth.state().expires_at_utc_ms, None);
        }

        // A create starts with no expiry, whatever the schedule held.
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        follow(&mut auth, set_expiry(Some(10)));
        follow(
            &mut auth,
            ScheduleLifecycleInput::Create {
                schedule_id: "schedule-1".into(),
                trigger_key: "trigger-0".into(),
                target_binding_key: "target-0".into(),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                planning_horizon_days: None,
                planning_horizon_occurrences: None,
            },
        );
        assert_eq!(auth.state().expires_at_utc_ms, None);

        // A deleted schedule takes neither appended input.
        follow(&mut auth, ScheduleLifecycleInput::Delete { at_utc_ms: 60 });
        for refused in [
            set_expiry(Some(70)),
            ScheduleLifecycleInput::ChooseOverdue { latest_only: false },
        ] {
            assert!(
                ScheduleLifecycleMachineMutator::apply(&mut auth, refused.clone()).is_err(),
                "{refused:?}"
            );
        }

        // A stored end as expired before the expiry it holds does not recover.
        let mut early = ScheduleLifecycleMachineAuthority::new().state().clone();
        early.expires_at_utc_ms = Some(10);
        early.ended_reason = Some(ScheduleEndReason::Expired);
        early.ended_at_utc_ms = Some(9);
        assert!(ScheduleLifecycleMachineAuthority::recover_from_state(early).is_err());
    }

    /// The newest only is a choice among the occurrences a catch-up window
    /// holds. A named choice arrives by ChooseOverdue: admitted beside a
    /// policy that catches up, refused beside one that does not, and a
    /// refused input changes nothing. Create and Revise keep their released
    /// members and decide the rest themselves: a create fires each, and a
    /// revise keeps the choice while the policy it is given catches up and
    /// gives it up otherwise. A stored state that holds the choice beside
    /// the skip policy does not recover.
    #[test]
    fn the_newest_only_is_admitted_beside_a_catch_up_policy_and_refused_beside_skip() {
        let revise = |misfire_policy: MisfirePolicy| ScheduleLifecycleInput::Revise {
            trigger_key: "trigger-0".into(),
            target_binding_key: "target-0".into(),
            misfire_policy,
            overlap_policy: OverlapPolicy::SkipIfRunning,
            missing_target_policy: MissingTargetPolicy::MarkMisfired,
            planning_horizon_days: 30,
            planning_horizon_occurrences: 64,
            at_utc_ms: 5,
        };
        let create = |misfire_policy: MisfirePolicy| ScheduleLifecycleInput::Create {
            schedule_id: "schedule-1".into(),
            trigger_key: "trigger-0".into(),
            target_binding_key: "target-0".into(),
            misfire_policy,
            overlap_policy: OverlapPolicy::SkipIfRunning,
            missing_target_policy: MissingTargetPolicy::MarkMisfired,
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        };
        let choose = |latest_only: bool| ScheduleLifecycleInput::ChooseOverdue { latest_only };
        let refused = |auth: &mut ScheduleLifecycleMachineAuthority, context: &str| {
            let before = auth.state().clone();
            assert!(
                matches!(
                    ScheduleLifecycleMachineMutator::apply(auth, choose(true)),
                    Err(ScheduleLifecycleMachineTransitionError::GuardRejected { .. })
                ),
                "{context}"
            );
            assert_eq!(
                auth.state(),
                &before,
                "{context}: a refused choice changes nothing"
            );
        };

        // After a create beside skip the newest only is refused; beside a
        // policy that catches up it is admitted.
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        follow(&mut auth, create(MisfirePolicy::Skip));
        refused(&mut auth, "created beside skip");
        follow(&mut auth, choose(false));
        assert!(!auth.state().overdue_latest_only);
        follow(&mut auth, create(MisfirePolicy::CatchUpWithin));
        let chosen = follow(&mut auth, choose(true));
        assert!(
            chosen.effects.is_empty(),
            "the choice says nothing by itself"
        );
        assert!(auth.state().overdue_latest_only);
        // A create fires each, whatever the schedule held.
        follow(&mut auth, create(MisfirePolicy::CatchUpWithin));
        assert!(!auth.state().overdue_latest_only);

        for pause_first in [false, true] {
            let mut auth = ScheduleLifecycleMachineAuthority::new();
            if pause_first {
                follow(&mut auth, ScheduleLifecycleInput::Pause { at_utc_ms: 1 });
            }
            follow(&mut auth, revise(MisfirePolicy::CatchUpWithin));
            let revision = auth.state().revision;
            follow(&mut auth, choose(true));
            assert!(auth.state().overdue_latest_only, "paused: {pause_first}");
            assert_eq!(auth.state().revision, revision, "the choice is no revise");
            // A revise that keeps a policy that catches up keeps the
            // choice: the machine's own decision.
            follow(&mut auth, revise(MisfirePolicy::CatchUpWithin));
            assert!(auth.state().overdue_latest_only, "paused: {pause_first}");
            let held = auth.state().clone();

            // A revise to skip: the machine gives the choice up with the
            // window, and it is a revise.
            follow(&mut auth, revise(MisfirePolicy::Skip));
            assert!(!auth.state().overdue_latest_only);
            assert_eq!(auth.state().revision, held.revision + 1);
            // Beside skip the newest only is refused; each is admitted.
            refused(&mut auth, "revised to skip");
            follow(&mut auth, choose(false));
            assert!(!auth.state().overdue_latest_only);
            // Each is set beside a policy that catches up too.
            follow(&mut auth, revise(MisfirePolicy::CatchUpWithin));
            follow(&mut auth, choose(true));
            follow(&mut auth, choose(false));
            assert!(!auth.state().overdue_latest_only);
        }

        let mut stored = ScheduleLifecycleMachineAuthority::new().state().clone();
        stored.overdue_latest_only = true;
        assert!(ScheduleLifecycleMachineAuthority::recover_from_state(stored).is_err());
    }

    /// The expiry and a named overdue choice belong to a revision's
    /// definition: the machine admits them only while the revision has
    /// planned nothing. Once a planning window is recorded both are refused
    /// and change nothing; a revise starts a new revision and admits them
    /// again. So neither can be stated apart from the create or the revise
    /// it belongs to once the schedule is in use.
    #[test]
    fn the_expiry_and_the_choice_are_refused_once_the_revision_has_planned() {
        let companions = || {
            [
                ScheduleLifecycleInput::SetExpiry {
                    expires_at_utc_ms: Some(100),
                },
                ScheduleLifecycleInput::ChooseOverdue { latest_only: false },
            ]
        };
        for pause_after_planning in [false, true] {
            let mut auth = ScheduleLifecycleMachineAuthority::new();
            // Before the revision plans: admitted.
            for companion in companions() {
                follow(&mut auth, companion);
            }
            follow(
                &mut auth,
                ScheduleLifecycleInput::RecordPlanningWindow {
                    planning_cursor_utc_ms: 5,
                    next_occurrence_ordinal: 1,
                },
            );
            if pause_after_planning {
                follow(&mut auth, ScheduleLifecycleInput::Pause { at_utc_ms: 6 });
            }
            // The revision has planned: refused, nothing changed.
            let planned = auth.state().clone();
            for companion in companions() {
                assert!(
                    matches!(
                        ScheduleLifecycleMachineMutator::apply(&mut auth, companion.clone()),
                        Err(ScheduleLifecycleMachineTransitionError::GuardRejected { .. })
                    ),
                    "paused: {pause_after_planning}: {companion:?} after a planning window"
                );
                assert_eq!(auth.state(), &planned);
            }
            // A revise starts a new revision, which has planned nothing.
            revise(&mut auth, 7);
            for companion in companions() {
                follow(&mut auth, companion);
            }
            assert_eq!(auth.state().expires_at_utc_ms, Some(100));
        }
    }

    /// A stored state from before the bound (any number of acknowledgements of
    /// earlier revisions) recovers unchanged, and its next revise drops them.
    #[test]
    fn a_stored_large_ack_set_recovers_and_the_next_revise_drops_it() {
        let mut stored = ScheduleLifecycleMachineAuthority::new().state().clone();
        stored.revision = 41;
        stored.superseded_ack_ids = (0..512)
            .map(|n| OccurrenceId(format!("occurrence-{n}")))
            .collect();

        let mut auth = ScheduleLifecycleMachineAuthority::recover_from_state(stored.clone())
            .expect("a stored set of any size recovers: no invariant reads its size");
        assert_eq!(auth.state(), &stored);

        revise(&mut auth, 1);
        assert_eq!(auth.state().revision, 42);
        assert!(
            auth.state().superseded_ack_ids.is_empty(),
            "the next revise must drop the stored acknowledgements, found {}",
            auth.state().superseded_ack_ids.len()
        );

        let mut auth = ScheduleLifecycleMachineAuthority::recover_from_state(stored)
            .expect("a stored set of any size recovers");
        ScheduleLifecycleMachineMutator::apply(
            &mut auth,
            ScheduleLifecycleInput::Delete { at_utc_ms: 1 },
        )
        .expect("Delete from Active must succeed");
        assert!(
            auth.state().superseded_ack_ids.is_empty(),
            "the next delete must drop the stored acknowledgements, found {}",
            auth.state().superseded_ack_ids.len()
        );
    }

    /// RecordSpent ends an Active schedule beside its phase: the reason and
    /// the time are recorded, the phase stays Active, and one notice says
    /// so. Sent again it changes nothing and says nothing: the first end's
    /// time stays.
    #[test]
    fn record_spent_ends_an_active_schedule_and_keeps_its_phase() {
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        assert_eq!(auth.state().ended_reason, None);
        assert_eq!(auth.state().ended_at_utc_ms, None);

        let spent = follow(
            &mut auth,
            ScheduleLifecycleInput::RecordSpent { at_utc_ms: 7 },
        );
        assert_eq!(spent.from_phase, ScheduleLifecycleState::Active);
        assert_eq!(spent.to_phase, ScheduleLifecycleState::Active);
        says_phase(&spent, ScheduleLifecycleState::Active);
        assert_eq!(auth.state().ended_reason, Some(ScheduleEndReason::Spent));
        assert_eq!(auth.state().ended_at_utc_ms, Some(7));
        assert_eq!(auth.state().revision, 1, "an end is no revision");

        let ended = auth.state().clone();
        let again = follow(
            &mut auth,
            ScheduleLifecycleInput::RecordSpent { at_utc_ms: 9 },
        );
        assert_eq!(again.to_phase, ScheduleLifecycleState::Active);
        assert!(again.effects.is_empty(), "{:?}", again.effects);
        assert_eq!(auth.state(), &ended, "the first end stays as it was");
    }

    /// A Paused schedule ends Paused, whoever's pause it is, and a pause or
    /// a resume afterwards leaves the end as it is.
    #[test]
    fn record_spent_ends_a_paused_schedule_and_a_pause_or_resume_keeps_the_end() {
        let mut auth = ScheduleLifecycleMachineAuthority::new();
        follow(
            &mut auth,
            ScheduleLifecycleInput::PauseForTarget { at_utc_ms: 1 },
        );
        let spent = follow(
            &mut auth,
            ScheduleLifecycleInput::RecordSpent { at_utc_ms: 2 },
        );
        assert_eq!(spent.to_phase, ScheduleLifecycleState::Paused);
        says_phase(&spent, ScheduleLifecycleState::Paused);
        assert!(
            auth.state().paused_for_target,
            "the pause stays the target's"
        );
        assert_eq!(auth.state().ended_reason, Some(ScheduleEndReason::Spent));
        assert_eq!(auth.state().ended_at_utc_ms, Some(2));

        let again = follow(
            &mut auth,
            ScheduleLifecycleInput::RecordSpent { at_utc_ms: 3 },
        );
        assert!(again.effects.is_empty(), "{:?}", again.effects);
        assert_eq!(auth.state().ended_at_utc_ms, Some(2));

        for input in [
            ScheduleLifecycleInput::ResumeForTarget { at_utc_ms: 4 },
            ScheduleLifecycleInput::Pause { at_utc_ms: 5 },
            ScheduleLifecycleInput::Resume { at_utc_ms: 6 },
            ScheduleLifecycleInput::UpdatePlanningConfig {
                planning_horizon_days: 7,
                planning_horizon_occurrences: 8,
            },
        ] {
            follow(&mut auth, input.clone());
            assert_eq!(
                auth.state().ended_reason,
                Some(ScheduleEndReason::Spent),
                "{input:?}"
            );
            assert_eq!(auth.state().ended_at_utc_ms, Some(2), "{input:?}");
        }
        assert_eq!(auth.state().lifecycle_phase, ScheduleLifecycleState::Active);
    }

    /// A revise gives the schedule a trigger again and a delete leaves a
    /// tombstone: both clear the end, from Active and from Paused. A
    /// Deleted schedule is not ended by a late report.
    #[test]
    fn a_revise_or_a_delete_clears_the_end_and_a_deleted_schedule_is_not_ended() {
        for pause_first in [false, true] {
            let mut auth = ScheduleLifecycleMachineAuthority::new();
            if pause_first {
                follow(&mut auth, ScheduleLifecycleInput::Pause { at_utc_ms: 1 });
            }
            follow(
                &mut auth,
                ScheduleLifecycleInput::RecordSpent { at_utc_ms: 2 },
            );
            revise(&mut auth, 3);
            assert_eq!(auth.state().ended_reason, None, "paused: {pause_first}");
            assert_eq!(auth.state().ended_at_utc_ms, None, "paused: {pause_first}");

            // The redefined schedule can end again, at its own time.
            follow(
                &mut auth,
                ScheduleLifecycleInput::RecordSpent { at_utc_ms: 4 },
            );
            assert_eq!(auth.state().ended_at_utc_ms, Some(4));

            follow(&mut auth, ScheduleLifecycleInput::Delete { at_utc_ms: 5 });
            assert_eq!(
                auth.state().lifecycle_phase,
                ScheduleLifecycleState::Deleted
            );
            assert_eq!(auth.state().ended_reason, None, "paused: {pause_first}");
            assert_eq!(auth.state().ended_at_utc_ms, None, "paused: {pause_first}");

            let deleted = auth.state().clone();
            let late = follow(
                &mut auth,
                ScheduleLifecycleInput::RecordSpent { at_utc_ms: 6 },
            );
            assert_eq!(late.to_phase, ScheduleLifecycleState::Deleted);
            assert!(late.effects.is_empty(), "{:?}", late.effects);
            assert_eq!(auth.state(), &deleted);
        }
    }

    /// The reason and the time of an end are one fact: a stored state with
    /// one of them and not the other does not recover, and neither does a
    /// Deleted state that says it ended.
    #[test]
    fn a_stored_end_without_its_other_half_does_not_recover() {
        let initial = ScheduleLifecycleMachineAuthority::new().state().clone();

        let mut reason_only = initial.clone();
        reason_only.ended_reason = Some(ScheduleEndReason::Spent);
        assert!(ScheduleLifecycleMachineAuthority::recover_from_state(reason_only).is_err());

        let mut time_only = initial.clone();
        time_only.ended_at_utc_ms = Some(1);
        assert!(ScheduleLifecycleMachineAuthority::recover_from_state(time_only).is_err());

        let mut ended = initial;
        ended.ended_reason = Some(ScheduleEndReason::Spent);
        ended.ended_at_utc_ms = Some(1);
        ScheduleLifecycleMachineAuthority::recover_from_state(ended.clone())
            .expect("an ended Active state recovers");

        let mut deleted_ended = ended;
        deleted_ended.lifecycle_phase = ScheduleLifecycleState::Deleted;
        assert!(ScheduleLifecycleMachineAuthority::recover_from_state(deleted_ended).is_err());
    }
}
