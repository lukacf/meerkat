use super::OptionValueExt;
use meerkat_machine_dsl::machine;

machine! {
    machine OccurrenceLifecycleMachine {
        version: 9,
        rust: "self" / "catalog::dsl::occurrence_lifecycle",

        state {
            lifecycle_phase: OccurrenceLifecycleState,
            occurrence_id: OccurrenceId,
            schedule_id: ScheduleId,
            schedule_revision: u64,
            occurrence_ordinal: u64,
            trigger_key: TriggerKey,
            target_binding_key: TargetBindingId,
            misfire_policy: Enum<MisfirePolicy>,
            misfire_policy_key: String,
            overlap_policy: Enum<OverlapPolicy>,
            overlap_policy_key: String,
            missing_target_policy: Enum<MissingTargetPolicy>,
            missing_target_policy_key: String,
            due_at_utc_ms: u64,
            misfire_deadline_utc_ms: u64,
            claimed_by: Option<ClaimOwner>,
            lease_expires_at_utc_ms: Option<u64>,
            claimed_at_utc_ms: Option<u64>,
            claim_token: Option<ClaimToken>,
            delivery_correlation_id: Option<CorrelationId>,
            target_materialized_session_id: Option<SessionId>,
            receipt_recorded_at_utc_ms: Option<u64>,
            last_receipt_recorded_at_utc_ms: Option<u64>,
            last_receipt_attempt: Option<u64>,
            last_receipt_stage: Option<Enum<DeliveryReceiptStage>>,
            last_receipt_failure_class: Option<Enum<OccurrenceFailureClass>>,
            last_receipt_detail: Option<String>,
            last_receipt_correlation_id: Option<CorrelationId>,
            last_receipt_materialized_session_id: Option<SessionId>,
            runtime_outcome_key: Option<RuntimeOutcomeKey>,
            receipt_stage: Option<Enum<DeliveryReceiptStage>>,
            receipt_failure_class: Option<Enum<OccurrenceFailureClass>>,
            receipt_detail: Option<String>,
            failure_class: Option<Enum<OccurrenceFailureClass>>,
            failure_detail: Option<String>,
            dispatched_at_utc_ms: Option<u64>,
            completed_at_utc_ms: Option<u64>,
            attempt_count: u64,
            superseded_by_revision: Option<u64>,
            // 0.7.2 D2a (disciplined shell inputs): typed late-arrival record.
            // A delivery resolution (Complete / ResolveRuntimeCompletion /
            // ResolveDeliveryCompletionFailure / ResolveDeliveryFailure) that
            // arrives after this occurrence was superseded is a legitimate
            // interleaving, not an error. The machine accepts it as a
            // self-loop in Superseded and records what the delivery actually
            // did as a machine-owned fact instead of guard-rejecting the
            // completion waiter.
            late_completion_recorded_at_utc_ms: Option<u64>,
            late_completion_resolution: Option<Enum<LateCompletionResolutionClass>>,
            late_completion_detail: Option<String>,
            // 0.7.2 D2a: count of completion-shaped arrivals that bore a
            // stale claim (attempt/claim-token no longer current). The store
            // shell screens those arrivals before they can mutate lifecycle
            // state; the screen verdict is fed back here as a typed
            // classification so the abandonment is a machine fact, never a
            // silent drop.
            stale_completion_arrivals: u64,
            // Latest wins among overdue occurrences, a choice of the catch-up
            // misfire policy the occurrence was planned under. Where it is
            // set, a never-claimed Pending occurrence ends Superseded when a
            // later occurrence of the same schedule and revision is due too,
            // and `superseded_by_occurrence` names that occurrence, beside
            // its own revision in `superseded_by_revision`. The store
            // observes which later occurrence is due; this machine decides.
            // A state stored before these fields recovers as false and None:
            // every occurrence it holds fires as before.
            overdue_latest_only: bool,
            superseded_by_occurrence: Option<OccurrenceId>,
            // How many due times of its schedule this occurrence stands for.
            // Under latest only the planner resumes at the newest due time
            // that has passed, so the due times between its cursor and that
            // one are never planned: the occurrence planned for it is
            // admitted with how many they were (PlanStandsFor, beside its
            // PlanOccurrence). When the occurrence is claimed for the
            // first time, its claimer states every due time its wake
            // replaces: those never planned, each occurrence that ended
            // for it, and what each of those stood for in turn
            // (RecordReplacedDueTimes, beside its Claim), and the count is
            // raised to that number. It never falls and is set by no other
            // input. Absent when the occurrence stands for none, and on
            // every occurrence stored before the field.
            missed_due_times: Option<u64>,
            // A schedule can name a condition its host checks when an
            // occurrence is delivered. The host reports whether it is met
            // (ResolveCondition) and this machine decides what follows: an
            // occurrence whose condition is not met ends Skipped without a
            // dispatch ever starting. Such a skip carries no failure class,
            // so this member is its typed reason. A state stored before the
            // member recovers as false.
            condition_not_met: bool,
            // Bind before exposing a resident delivery. A missing binding on
            // an earlier, unproven dispatch is not permission to choose anew.
            resident_session_id: Option<SessionId>,
            resident_binding_open: bool,
            // The claim may retry a dispatch with no recorded admission.
            // If a busy probe bars a fresh run, check that dispatch first.
            unproven_in_window: bool,
            // Only a committed busy probe permits a negative lookup to skip.
            busy_lookup_only: bool,
            // A direct member send may make a new Begin only if its
            // first attempt was covered by the reservation protocol.
            // Retain this through lease loss and every subsequent claim.
            member_begin_permitted: bool,
        }

        init(Pending) {
            occurrence_id = "occurrence-0",
            schedule_id = "schedule-0",
            schedule_revision = 1,
            occurrence_ordinal = 0,
            trigger_key = "trigger-0",
            target_binding_key = "target-0",
            misfire_policy = MisfirePolicy::Skip,
            misfire_policy_key = "misfire:skip",
            overlap_policy = OverlapPolicy::SkipIfRunning,
            overlap_policy_key = "overlap:skip_if_running",
            missing_target_policy = MissingTargetPolicy::MarkMisfired,
            missing_target_policy_key = "missing_target:mark_misfired",
            due_at_utc_ms = 1,
            misfire_deadline_utc_ms = 1,
            claimed_by = None,
            lease_expires_at_utc_ms = None,
            claimed_at_utc_ms = None,
            claim_token = None,
            delivery_correlation_id = None,
            target_materialized_session_id = None,
            receipt_recorded_at_utc_ms = None,
            last_receipt_recorded_at_utc_ms = None,
            last_receipt_attempt = None,
            last_receipt_stage = None,
            last_receipt_failure_class = None,
            last_receipt_detail = None,
            last_receipt_correlation_id = None,
            last_receipt_materialized_session_id = None,
            runtime_outcome_key = None,
            receipt_stage = None,
            receipt_failure_class = None,
            receipt_detail = None,
            failure_class = None,
            failure_detail = None,
            dispatched_at_utc_ms = None,
            completed_at_utc_ms = None,
            attempt_count = 0,
            superseded_by_revision = None,
            late_completion_recorded_at_utc_ms = None,
            late_completion_resolution = None,
            late_completion_detail = None,
            stale_completion_arrivals = 0,
            overdue_latest_only = false,
            superseded_by_occurrence = None,
            missed_due_times = None,
            condition_not_met = false,
            resident_session_id = None,
            resident_binding_open = false,
            unproven_in_window = false,
            busy_lookup_only = false,
            member_begin_permitted = false,
        }

        terminal [Completed, Skipped, Misfired, Superseded, DeliveryFailed]

        phase OccurrenceLifecycleState {
            Pending,
            Claimed,
            Dispatching,
            AwaitingCompletion,
            Completed,
            Skipped,
            Misfired,
            Superseded,
            DeliveryFailed,
        }

        input OccurrenceLifecycleInput {
            PlanOccurrence {
                occurrence_id: OccurrenceId,
                schedule_id: ScheduleId,
                schedule_revision: u64,
                occurrence_ordinal: u64,
                trigger_key: TriggerKey,
                target_binding_key: TargetBindingId,
                misfire_policy: Enum<MisfirePolicy>,
                misfire_policy_key: String,
                overlap_policy: Enum<OverlapPolicy>,
                overlap_policy_key: String,
                missing_target_policy: Enum<MissingTargetPolicy>,
                missing_target_policy_key: String,
                target_materialized_session_id: Option<SessionId>,
                due_at_utc_ms: u64,
                misfire_deadline_utc_ms: u64,
                direct_mob_member: bool,
            },
            SyncTargetSnapshot { target_binding_key: TargetBindingId, target_materialized_session_id: Option<SessionId> },
            RecordReceipt {
                correlation_id: Option<CorrelationId>,
                detail: Option<String>,
                materialized_session_id: Option<SessionId>,
                runtime_outcome_key: Option<RuntimeOutcomeKey>
            },
            // `admission_evidence` is what the occurrence's receipt history
            // proves about its earlier attempts' target admission: a
            // DispatchAccepted receipt (Accepted), only a DispatchStarted one
            // (Started), or neither (Unrecorded). The store derives it from
            // the history, which no state field carries.
            ClassifyDue { now_utc_ms: u64, admission_evidence: Enum<AdmissionEvidence> },
            // Terminality classification. This machine owns the lifecycle_phase
            // and the terminal-phase SET (`terminal [Completed, Skipped,
            // Misfired, Superseded, DeliveryFailed]` above). The shell extracts
            // no fact — it drives this input over the occurrence's recovered
            // machine state and mirrors the emitted
            // OccurrenceTerminalityClassified.terminal, failing closed. Each
            // transition self-loops in its phase (classification never mutates
            // lifecycle state).
            ClassifyOccurrenceTerminality {},
            // Claimed-occurrence pre-dispatch reconciliation. The driver shell
            // observes the owning schedule's current phase and revision (pure
            // observations) and feeds them here together with the occurrence's
            // own claimed schedule_revision (already machine-owned state). The
            // occurrence authority — not the driver — classifies the dispatch
            // disposition: a paused schedule freezes the claim, a deleted
            // schedule or a stale claimed revision supersedes it, a claimed
            // revision ahead of the schedule is an impossible/corrupt fact, and
            // otherwise the claim is ready to dispatch.
            ClassifyClaimedDispatchDisposition {
                schedule_phase: Enum<ClaimedDispatchSchedulePhase>,
                current_schedule_revision: u64
            },
            // Post-completion supersession reconciliation. After a dispatched
            // occurrence's delivery completes, the driver shell observes the
            // owning schedule's current phase and revision (pure observations)
            // and feeds them here against the occurrence's own claimed
            // schedule_revision (already machine-owned state). The occurrence
            // authority — not the driver — classifies whether the completed
            // delivery is superseded (the schedule was deleted, or the claim is
            // for a stale revision behind the schedule's current revision) or
            // should proceed to terminalize on its delivery result. Unlike the
            // pre-dispatch disposition, a paused schedule does NOT supersede a
            // delivery that has already completed.
            ClassifyCompletionSupersession {
                schedule_phase: Enum<ClaimedDispatchSchedulePhase>,
                current_schedule_revision: u64
            },
            Claim {
                owner_id: ClaimOwner,
                at_utc_ms: u64,
                lease_expires_at_utc_ms: u64,
                claim_token: ClaimToken,
                direct_mob_member: bool,
                admission_evidence: Enum<AdmissionEvidence>
            },
            DispatchStarted { correlation_id: Option<CorrelationId>, at_utc_ms: u64 },
            // Target admission returned after the durable DispatchStarted
            // intent was committed. The correlation id is deliberately not an
            // input here: this transition can only retain the machine-owned
            // identity committed before the external effect.
            DispatchAccepted {
                admission_outcome: Enum<DeliveryAdmissionOutcome>,
                at_utc_ms: u64
            },
            AwaitCompletion { at_utc_ms: u64 },
            Complete { at_utc_ms: u64 },
            ResolveRuntimeCompletion {
                outcome: Enum<RuntimeCompletionOutcome>,
                detail: Option<String>,
                at_utc_ms: u64
            },
            ResolveDeliveryCompletionFailure {
                reason: Enum<DeliveryCompletionFailureReason>,
                detail: Option<String>,
                at_utc_ms: u64
            },
            ResolveDeliveryFailure {
                reason: Enum<DeliveryFailureReason>,
                detail: Option<String>,
                at_utc_ms: u64
            },
            // `redelivery` is the redelivery the claim named in its effects:
            // AfterAdmission (ReclaimedAfterAdmission), AfterUnprovenDispatch
            // (ReclaimedAfterUnprovenDispatch), or Ordinary. A redelivery
            // starts no new run. The target snapshot identifies a resident
            // identity even on a row written before session pinning. A direct
            // Mob member send has a separate durable delivery record.
            ResolveTargetProbe {
                outcome: Enum<OccurrenceTargetProbeOutcome>,
                redelivery: Enum<ClaimRedelivery>,
                detail: Option<String>,
                at_utc_ms: u64,
                resident_identity: bool,
                direct_mob_member: bool
            },
            ResolveDueMisfire { detail: Option<String>, at_utc_ms: u64 },
            Supersede { superseded_by_revision: u64, at_utc_ms: u64 },
            // Lease renewal (2026-07 P0: the firing host granted a fixed 60s
            // lease and NOTHING renewed it, while a session-target delivery
            // holds the lease across an entire turn — minutes are routine.
            // The expired-lease reclaim then dispatched a duplicate turn
            // under CatchUpWithin, or false-misfired a still-running
            // delivery under Skip). The live deliverer presents its claim
            // token; only the current token holder may extend its own lease,
            // and only while the delivery is actually in flight
            // (Dispatching / AwaitingCompletion). A lease that genuinely
            // expires therefore means the deliverer is presumed dead and
            // reclaim stays legal.
            RenewLease { claim_token: ClaimToken, lease_expires_at_utc_ms: u64, at_utc_ms: u64 },
            LeaseExpired { direct_mob_member: bool, at_utc_ms: u64 },
            ReleaseLeaseForPausedSchedule { direct_mob_member: bool, at_utc_ms: u64 },
            ClassifyTransitionFailure {
                refusal_kind: Enum<OccurrenceTransitionFailureRefusalKind>,
                trigger: Enum<OccurrenceLifecycleInputVariant>
            },
            // 0.7.2 D2a: typed classification of a completion-shaped arrival
            // whose claim evidence (attempt count / claim token) is no longer
            // current. The store shell screens such arrivals before they can
            // reach lifecycle transitions; instead of dropping the screened
            // arrival silently (`Ok(None)` → `Ok(false)`), the shell feeds the
            // screen verdict back through this input so the occurrence
            // authority records the abandonment as a machine fact. Total in
            // every phase for completion-shaped triggers: stale arrivals can
            // race any later lifecycle state (released lease, reclaim, pause,
            // delete, terminal outcomes).
            ClassifyStaleCompletionArrival {
                trigger: Enum<OccurrenceLifecycleInputVariant>
            },
            // Inputs added after the published ones are declared here, last,
            // so the generated InputKind keeps every earlier discriminant.
            //
            // A Pending occurrence past its misfire deadline whose earlier
            // attempts recorded their dispatch, and which used up its
            // reclaims. It carries the evidence so a row without any fails
            // closed.
            ResolveReclaimExhausted {
                admission_evidence: Enum<AdmissionEvidence>,
                detail: Option<String>,
                at_utc_ms: u64
            },
            // A reclaim past the misfire deadline of an occurrence whose
            // earlier attempt recorded only its dispatch start found that the
            // target never admitted the delivery. It carries the evidence so
            // an admitted occurrence fails closed.
            ResolveUnprovenLateNotAdmitted {
                admission_evidence: Enum<AdmissionEvidence>,
                detail: Option<String>,
                at_utc_ms: u64
            },
            // The driver stops handling a claimed occurrence before its
            // dispatch start is recorded (a schedule read, the target probe
            // or the dispatch-start write failed) and gives the claim back.
            // Under the shipped defaults the claim lease outlasts the skip
            // grace, so a claim left to lapse is always past its misfire
            // deadline; giving it back lets the next scan decide while the
            // window may still be open. Legal from Claimed only: nothing is
            // in flight before DispatchStarted. It carries what the receipt
            // history proves about earlier attempts, and gives back only a
            // claim with no recorded dispatch: an occurrence whose earlier
            // attempt recorded its dispatch may be reclaimed past its
            // deadline for a bounded number of attempts, and those stay one
            // per claim lease, never one per failed tick.
            ReleaseClaimBeforeDispatch {
                direct_mob_member: bool,
                admission_evidence: Enum<AdmissionEvidence>,
                at_utc_ms: u64
            },
            // Latest wins among overdue occurrences. The store's claim scan
            // observes a later occurrence that is due and still pending, and
            // states its id, its schedule, its revision and its due time. The
            // occurrence authority decides: only an occurrence planned with
            // the choice, never claimed and still Pending ends Superseded,
            // and only by an occurrence of its own schedule and revision that
            // is due later than it and due by now.
            SupersedeByLaterDue {
                later_occurrence_id: OccurrenceId,
                later_schedule_id: ScheduleId,
                later_schedule_revision: u64,
                later_due_at_utc_ms: u64,
                at_utc_ms: u64
            },
            // What a planned occurrence stands for under its schedule's
            // overdue choice: whether the schedule fires the newest only,
            // and how many due times that were never planned this
            // occurrence stands for. It is the companion of PlanOccurrence,
            // which keeps its released members: the planner applies it
            // after the plan, under one hold of the machine and in the
            // plan's own write, so no stored occurrence shows the state
            // between the two. The machine admits the choice only beside
            // a misfire policy that catches up and a count only under the
            // choice, never a count of zero. Appended last: no existing
            // input's discriminant moves.
            PlanStandsFor {
                overdue_latest_only: bool,
                missed_due_times: Option<u64>
            },
            // Latest only: every due time the wake of this occurrence
            // replaces, as the store counted them in the claim's own
            // transaction. It is the companion of Claim, which keeps its
            // released members: the claimer applies it right after the
            // first claim, under one hold of the machine and in the
            // claim's own write. The machine admits it only on an
            // occurrence claimed for the first time whose dispatch has
            // not started, so no count exists without its claim.
            // Appended last.
            RecordReplacedDueTimes { replaced_due_times: u64 },
            // The host's verdict on the condition the occurrence's schedule
            // names, reported while the occurrence is claimed and before
            // its dispatch starts. The host says only met or not met; the
            // machine decides what follows. Appended last.
            ResolveCondition {
                met: bool,
                detail: Option<String>,
                at_utc_ms: u64
            },
            // A delivery returned deferred. The driver reports the mode
            // from this claim's effects and the store's clock, including
            // the time of the renewal that proved this attempt current.
            ClassifyDeferredRedrive {
                claim_token: ClaimToken,
                redelivery: Enum<ClaimRedelivery>,
                now_utc_ms: u64
            },
            ResolveResidentSession {
                claim_token: ClaimToken,
                session_id: Option<SessionId>,
                existing_only: bool,
                now_utc_ms: u64
            },
            ResolveBusyNotAdmitted { at_utc_ms: u64 },
        }

        effect OccurrenceLifecycleEffect {
            Claimed,
            DispatchStarted,
            DispatchAccepted,
            AwaitingCompletion,
            Completed,
            Skipped,
            Misfired,
            Superseded,
            // Reciprocal-ack effect (wave-d D-f): after the occurrence
            // absorbs a Supersede it reports the superseding revision and
            // its own occurrence_id back to the schedule authority so the
            // schedule side observes which occurrences it actually
            // superseded (instead of firing a one-way Supersede and
            // hoping).
            OccurrencesSuperseded { occurrence_id: OccurrenceId, superseding_revision: u64 },
            DueNoAction,
            DueClaimEligible,
            DueMisfireRequired,
            DueLeaseExpired,
            // Terminality verdict over the machine-owned lifecycle_phase. The
            // shell mirrors `terminal`; it decides nothing.
            OccurrenceTerminalityClassified { terminal: bool },
            // Claimed-occurrence pre-dispatch disposition decided by the
            // occurrence authority. The driver shell mirrors `disposition`:
            // Frozen releases the lease for the paused schedule, Supersede
            // terminalizes the occurrence against `superseded_by_revision`,
            // Ready continues to dispatch, and FutureRevision is an impossible
            // fact the driver surfaces as an internal error.
            ClaimedDispatchDispositionClassified {
                disposition: Enum<ClaimedDispatchDisposition>,
                superseded_by_revision: Option<u64>,
            },
            // Post-completion supersession disposition decided by the
            // occurrence authority. The driver shell mirrors `disposition`:
            // Supersede terminalizes the completed occurrence against
            // `superseded_by_revision`, and Proceed continues to terminalize on
            // the occurrence's delivery result.
            CompletionSupersessionClassified {
                disposition: Enum<CompletionSupersessionDisposition>,
                superseded_by_revision: Option<u64>,
            },
            DeliveryFailed,
            LeaseExpired,
            // The current claim-token holder extended its own lease while its
            // delivery is still in flight. Pure acknowledgement for the
            // renewing shell; no receipt and no owner realization.
            LeaseRenewed,
            TransitionFailureClassified {
                phase: Enum<OccurrenceLifecycleState>,
                refusal_kind: Enum<OccurrenceTransitionFailureRefusalKind>,
                trigger: Enum<OccurrenceLifecycleInputVariant>,
                public_class: Enum<OccurrenceTransitionFailureClassKind>,
            },
            // 0.7.2 D2a: a delivery resolution arrived after this occurrence
            // was superseded and was recorded as a typed late-arrival fact.
            // The driver shell mirrors this to know the arrival landed as a
            // late record (no fresh terminal receipt is minted for it) instead
            // of treating the machine's answer as a guard rejection.
            LateCompletionResolutionRecorded {
                resolution: Enum<LateCompletionResolutionClass>,
            },
            // 0.7.2 D2a: a completion-shaped arrival bearing stale claim
            // evidence was classified. Pure observability for the shell
            // (debug-level, never ERROR); the lifecycle state is untouched.
            StaleCompletionArrivalClassified {
                phase: Enum<OccurrenceLifecycleState>,
                trigger: Enum<OccurrenceLifecycleInputVariant>,
            },
            // Effects added after the published ones are declared here, last,
            // so the generated EffectKind keeps every earlier discriminant.
            //
            // A Pending occurrence past its misfire deadline whose recorded
            // dispatch used up its reclaims: the store resolves it with
            // ResolveReclaimExhausted.
            DueReclaimExhausted,
            // The claim reclaims an occurrence whose earlier attempt recorded
            // its admission: the driver redelivers it without a fresh
            // admission, and the occurrence waits for that input's outcome.
            ReclaimedAfterAdmission,
            // The claim reclaims, past its misfire deadline, an occurrence
            // whose earlier attempt recorded only its dispatch start: the
            // driver asks the target whether it admitted the delivery, and
            // never delivers it fresh.
            ReclaimedAfterUnprovenDispatch,
            // A repeat keeps the original claim, identity and delivery mode.
            DeferredRedriveClassified { allowed: bool },
            ResidentSessionResolved { session_id: Option<SessionId>, observe_only: bool },
            CheckBusyAdmission,
        }

        helper is_live_claim_phase(phase: OccurrenceLifecycleState) -> bool {
            phase == Phase::Claimed || phase == Phase::Dispatching || phase == Phase::AwaitingCompletion
        }

        invariant live_claim_requires_owner {
            !is_live_claim_phase(self.lifecycle_phase) || self.claimed_by != None
        }

        // Every superseded occurrence records a revision, as before. One
        // that a later due occurrence replaced (latest wins) records the
        // revision it ended under, its own, and names that occurrence in
        // `superseded_by_occurrence`: a reader of an earlier release recovers
        // it as a well-formed superseded occurrence.
        invariant superseded_records_revision {
            self.lifecycle_phase != Phase::Superseded || self.superseded_by_revision != None
        }

        invariant superseded_by_occurrence_only_when_superseded {
            self.superseded_by_occurrence == None || self.lifecycle_phase == Phase::Superseded
        }

        invariant superseded_by_occurrence_ends_under_its_own_revision {
            self.superseded_by_occurrence == None
            || (
                self.superseded_by_revision != None
                && self.superseded_by_revision.get("value") == self.schedule_revision
            )
        }

        invariant superseded_by_occurrence_only_under_latest_only {
            self.superseded_by_occurrence == None || self.overdue_latest_only == true
        }

        invariant latest_only_only_under_catch_up_within {
            self.overdue_latest_only == false
                || self.misfire_policy == MisfirePolicy::CatchUpWithin
        }

        invariant missed_due_times_only_under_latest_only {
            self.missed_due_times == None || self.overdue_latest_only == true
        }

        invariant condition_not_met_only_when_skipped {
            self.condition_not_met == false || self.lifecycle_phase == Phase::Skipped
        }

        invariant missed_due_times_is_never_zero {
            self.missed_due_times != Some(0)
        }

        invariant delivery_failed_records_failure_class {
            self.lifecycle_phase != Phase::DeliveryFailed || self.failure_class != None
        }

        invariant misfire_deadline_not_before_due {
            self.misfire_deadline_utc_ms >= self.due_at_utc_ms
        }

        // 0.7.2 D2a: late-arrival records only exist on superseded
        // occurrences (Superseded is terminal, so once recorded the pairing
        // holds forever).
        invariant late_completion_only_after_supersession {
            self.late_completion_resolution == None || self.lifecycle_phase == Phase::Superseded
        }

        invariant late_completion_resolution_requires_timestamp {
            self.late_completion_resolution == None || self.late_completion_recorded_at_utc_ms != None
        }

        invariant late_completion_timestamp_requires_resolution {
            self.late_completion_recorded_at_utc_ms == None || self.late_completion_resolution != None
        }

        invariant late_completion_detail_requires_resolution {
            self.late_completion_detail == None || self.late_completion_resolution != None
        }

        // These lifecycle effects align committed rows with typed results.
        // Only DispatchStarted authorizes target-side I/O; the occurrence row
        // plus stable delivery identity is its durable replay intent.
        disposition Claimed => local seam SurfaceResultAlignment,
        disposition DispatchStarted => external seam OwnerRealizationOnly,
        disposition DispatchAccepted => local seam SurfaceResultAlignment,
        disposition AwaitingCompletion => local seam SurfaceResultAlignment,
        disposition Completed => local seam SurfaceResultAlignment,
        disposition Skipped => local seam SurfaceResultAlignment,
        disposition Misfired => local seam SurfaceResultAlignment,
        disposition Superseded => local seam SurfaceResultAlignment,
        disposition OccurrencesSuperseded => routed [ScheduleLifecycleMachine] seam NoOwnerRealization,
        disposition DueNoAction => local seam NoOwnerRealization,
        disposition DueClaimEligible => local seam NoOwnerRealization,
        disposition DueMisfireRequired => local seam NoOwnerRealization,
        disposition DueLeaseExpired => local seam NoOwnerRealization,
        disposition DueReclaimExhausted => local seam NoOwnerRealization,
        // The driver mirrors these to choose the redelivery: one that may
        // only find the earlier admission, never admit fresh.
        disposition CheckBusyAdmission => local seam SurfaceResultAlignment,
        disposition ReclaimedAfterAdmission => local seam SurfaceResultAlignment,
        disposition ReclaimedAfterUnprovenDispatch => local seam SurfaceResultAlignment,
        disposition OccurrenceTerminalityClassified => local seam NoOwnerRealization,
        disposition ClaimedDispatchDispositionClassified => local seam NoOwnerRealization,
        disposition CompletionSupersessionClassified => local seam NoOwnerRealization,
        disposition DeliveryFailed => local seam SurfaceResultAlignment,
        disposition LeaseExpired => local seam SurfaceResultAlignment,
        // Lease renewal acknowledgement: the renewing driver observes it via
        // the store seam's returned effects; no receipt is minted for it.
        disposition LeaseRenewed => local seam NoOwnerRealization,
        disposition DeferredRedriveClassified => local seam NoOwnerRealization,
        disposition ResidentSessionResolved => local seam NoOwnerRealization,
        disposition TransitionFailureClassified => local seam SurfaceResultAlignment,
        // Late-arrival record: the driver mirrors it to align its receipt /
        // waiter-resolution behavior with the machine's verdict (the arrival
        // landed as a late record, not a fresh terminal transition).
        disposition LateCompletionResolutionRecorded => local seam SurfaceResultAlignment,
        // Stale-arrival classification: pure observability; no owner realizes
        // it beyond debug-level logging in the driver shell.
        disposition StaleCompletionArrivalClassified => local seam NoOwnerRealization,

        // --- Transition failure classification ---
        //
        // Public occurrence lifecycle error class is a machine fact. Shells
        // feed back the typed refusal evidence emitted by this generated
        // authority, and the occurrence machine owns the mapping from that
        // refusal to the public class exposed by the domain API.

        transition ClassifyTransitionFailurePlanRejected {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "plan_rejected" {
                (
                    trigger == OccurrenceLifecycleInputVariant::PlanOccurrence
                    || trigger == OccurrenceLifecycleInputVariant::PlanStandsFor
                )
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::PlanRejected
            }
        }

        transition ClassifyTransitionFailureTargetSyncRejected {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "target_sync_rejected" {
                trigger == OccurrenceLifecycleInputVariant::SyncTargetSnapshot
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::TargetSyncRejected
            }
        }

        transition ClassifyTransitionFailureReceiptRecordRejected {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "receipt_record_rejected" {
                trigger == OccurrenceLifecycleInputVariant::RecordReceipt
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::ReceiptRecordRejected
            }
        }

        transition ClassifyTransitionFailureDueClassificationRejected {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "due_classification_rejected" {
                trigger == OccurrenceLifecycleInputVariant::ClassifyDue
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::DueClassificationRejected
            }
        }

        transition ClassifyTransitionFailureClaimedDispatchDispositionRejected {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "claimed_dispatch_disposition_rejected" {
                trigger == OccurrenceLifecycleInputVariant::ClassifyClaimedDispatchDisposition
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::ClaimedDispatchClassificationRejected
            }
        }

        transition ClassifyTransitionFailureCompletionSupersessionRejected {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "completion_supersession_rejected" {
                trigger == OccurrenceLifecycleInputVariant::ClassifyCompletionSupersession
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::CompletionSupersessionClassificationRejected
            }
        }

        transition ClassifyTransitionFailureClaimRejectedPending {
            per_phase [Pending]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "claim_rejected_pending" {
                trigger == OccurrenceLifecycleInputVariant::Claim
                && refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::ClaimRejected
            }
        }

        transition ClassifyTransitionFailureNotPendingForClaim {
            per_phase [Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "not_pending_for_claim" {
                trigger == OccurrenceLifecycleInputVariant::Claim
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::NotPendingForClaim
            }
        }

        transition ClassifyTransitionFailureNotClaimed {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "not_claimed" {
                (
                    trigger == OccurrenceLifecycleInputVariant::DispatchStarted
                    || trigger == OccurrenceLifecycleInputVariant::ReleaseClaimBeforeDispatch
                )
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::NotClaimed
            }
        }

        transition ClassifyTransitionFailureNotDispatching {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "not_dispatching" {
                (
                    trigger == OccurrenceLifecycleInputVariant::DispatchAccepted
                    || trigger == OccurrenceLifecycleInputVariant::AwaitCompletion
                    || trigger == OccurrenceLifecycleInputVariant::ClassifyDeferredRedrive
                    || trigger == OccurrenceLifecycleInputVariant::ResolveResidentSession
                )
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::NotDispatching
            }
        }

        transition ClassifyTransitionFailureNotLeaseHolding {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "not_lease_holding" {
                (
                    trigger == OccurrenceLifecycleInputVariant::LeaseExpired
                    || trigger == OccurrenceLifecycleInputVariant::ReleaseLeaseForPausedSchedule
                    || trigger == OccurrenceLifecycleInputVariant::RenewLease
                )
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::NotLeaseHolding
            }
        }

        transition ClassifyTransitionFailureNotLiveForTerminal {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "not_live_for_terminal" {
                (
                    trigger == OccurrenceLifecycleInputVariant::Complete
                    || trigger == OccurrenceLifecycleInputVariant::ResolveRuntimeCompletion
                    || trigger == OccurrenceLifecycleInputVariant::ResolveDeliveryCompletionFailure
                    || trigger == OccurrenceLifecycleInputVariant::ResolveDeliveryFailure
                    || trigger == OccurrenceLifecycleInputVariant::ResolveBusyNotAdmitted
                    || trigger == OccurrenceLifecycleInputVariant::ResolveTargetProbe
                    || trigger == OccurrenceLifecycleInputVariant::ResolveDueMisfire
                    || trigger == OccurrenceLifecycleInputVariant::ResolveReclaimExhausted
                    || trigger == OccurrenceLifecycleInputVariant::ResolveUnprovenLateNotAdmitted
                    || trigger == OccurrenceLifecycleInputVariant::Supersede
                    || trigger == OccurrenceLifecycleInputVariant::SupersedeByLaterDue
                )
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::NotLiveForTerminal
            }
        }

        transition ClassifyTransitionFailureStaleCompletionArrivalRejected {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyTransitionFailure { refusal_kind, trigger }
            guard "stale_completion_arrival_rejected" {
                trigger == OccurrenceLifecycleInputVariant::ClassifyStaleCompletionArrival
                && (
                    refusal_kind == OccurrenceTransitionFailureRefusalKind::GuardRejected
                    || refusal_kind == OccurrenceTransitionFailureRefusalKind::NoMatchingTransition
                )
            }
            update {}
            to Pending
            emit TransitionFailureClassified {
                phase: self.lifecycle_phase,
                refusal_kind: refusal_kind,
                trigger: trigger,
                public_class: OccurrenceTransitionFailureClassKind::StaleCompletionArrivalClassificationRejected
            }
        }

        // --- Stale completion arrival classification (0.7.2 D2a) ---
        //
        // The store shell screens completion-shaped arrivals against the
        // occurrence's current claim evidence (attempt count + claim token)
        // before letting them mutate lifecycle state. When the screen finds
        // the arrival stale (the claim was released for a paused schedule,
        // expired and reclaimed, or the occurrence was superseded by a newer
        // attempt), the shell feeds the verdict back through this input. The
        // occurrence authority records the abandonment as a typed machine
        // fact and emits a classification effect; lifecycle state is never
        // mutated by a stale arrival. Total in every phase for
        // completion-shaped triggers — stale arrivals can race anything.

        transition ClassifyStaleCompletionArrivalObserved {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion, Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyStaleCompletionArrival { trigger }
            guard "completion_shaped_trigger" {
                trigger == OccurrenceLifecycleInputVariant::Complete
                || trigger == OccurrenceLifecycleInputVariant::ResolveRuntimeCompletion
                || trigger == OccurrenceLifecycleInputVariant::ResolveDeliveryCompletionFailure
                || trigger == OccurrenceLifecycleInputVariant::ResolveDeliveryFailure
                || trigger == OccurrenceLifecycleInputVariant::Supersede
            }
            update {
                self.stale_completion_arrivals += 1;
            }
            to Pending
            emit StaleCompletionArrivalClassified {
                phase: self.lifecycle_phase,
                trigger: trigger
            }
        }

        // --- Plan occurrence ---
        //
        // Occurrence creation is a semantic fact: id, schedule revision,
        // ordinal, due time, and target binding determine later dispatch
        // behavior. The shell may allocate opaque ids and carry full target
        // snapshots, but the machine owns accepting the planned occurrence
        // facts before the domain row is materialized.

        transition PlanOccurrenceFromPending {
            on input PlanOccurrence {
                occurrence_id,
                schedule_id,
                schedule_revision,
                occurrence_ordinal,
                trigger_key,
                target_binding_key,
                misfire_policy,
                misfire_policy_key,
                overlap_policy,
                overlap_policy_key,
                missing_target_policy,
                missing_target_policy_key,
                target_materialized_session_id,
                due_at_utc_ms,
                misfire_deadline_utc_ms,
                direct_mob_member
            }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.attempt_count == 0
                && self.claimed_by == None
                && self.claim_token == None
                && self.delivery_correlation_id == None
                && self.target_materialized_session_id == None
                && self.completed_at_utc_ms == None
                && self.superseded_by_revision == None
                && self.superseded_by_occurrence == None
                && misfire_deadline_utc_ms >= due_at_utc_ms
            }
            update {
                self.occurrence_id = occurrence_id;
                self.schedule_id = schedule_id;
                self.schedule_revision = schedule_revision;
                self.occurrence_ordinal = occurrence_ordinal;
                self.trigger_key = trigger_key;
                self.target_binding_key = target_binding_key;
                self.misfire_policy = misfire_policy;
                self.misfire_policy_key = misfire_policy_key;
                self.overlap_policy = overlap_policy;
                self.overlap_policy_key = overlap_policy_key;
                self.missing_target_policy = missing_target_policy;
                self.missing_target_policy_key = missing_target_policy_key;
                self.target_materialized_session_id = target_materialized_session_id;
                self.due_at_utc_ms = due_at_utc_ms;
                self.misfire_deadline_utc_ms = misfire_deadline_utc_ms;
                self.member_begin_permitted = direct_mob_member;
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claimed_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
                self.receipt_recorded_at_utc_ms = None;
                self.last_receipt_recorded_at_utc_ms = None;
                self.last_receipt_attempt = None;
                self.last_receipt_stage = None;
                self.last_receipt_failure_class = None;
                self.last_receipt_detail = None;
                self.last_receipt_correlation_id = None;
                self.last_receipt_materialized_session_id = None;
                self.runtime_outcome_key = None;
                self.receipt_stage = None;
                self.receipt_failure_class = None;
                self.receipt_detail = None;
                self.failure_class = None;
                self.failure_detail = None;
                self.dispatched_at_utc_ms = None;
                self.completed_at_utc_ms = None;
                self.attempt_count = 0;
                self.superseded_by_revision = None;
                self.late_completion_recorded_at_utc_ms = None;
                self.late_completion_resolution = None;
                self.late_completion_detail = None;
                self.stale_completion_arrivals = 0;
                // A plan starts as an occurrence of a schedule that fires
                // each overdue one and stands for no missed due time.
                // The choice and a count arrive by PlanStandsFor.
                self.overdue_latest_only = false;
                self.superseded_by_occurrence = None;
                self.missed_due_times = None;
                self.condition_not_met = false;
            }
            to Pending
        }

        // --- Due classification ---
        //
        // Store shells observe time and durable ordering, but occurrence
        // authority classifies due admission, pending misfire, and expired
        // lease reclaimability.

        transition ClassifyDuePendingFuture {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard { self.lifecycle_phase == Phase::Pending && now_utc_ms < self.due_at_utc_ms }
            to Pending
            emit DueNoAction
        }

        // Past the misfire deadline the misfire policy decides only for an
        // occurrence with no recorded dispatch. One whose earlier attempt
        // recorded its dispatch (Started) or its admission (Accepted) is
        // reclaimed past the deadline, up to five attempts, and then
        // resolved as exhausted. Inside the window every row claims as
        // before, whatever its evidence or attempt count. The three pending
        // arms are exclusive: misfire and exhausted both need the deadline
        // passed and split on the evidence.
        transition ClassifyDuePendingMisfire {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.due_at_utc_ms <= now_utc_ms
                && self.misfire_deadline_utc_ms < now_utc_ms
                && admission_evidence == AdmissionEvidence::Unrecorded
            }
            to Pending
            emit DueMisfireRequired
        }

        transition ClassifyDuePendingClaimEligible {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.due_at_utc_ms <= now_utc_ms
                && (
                    now_utc_ms <= self.misfire_deadline_utc_ms
                    || (
                        admission_evidence != AdmissionEvidence::Unrecorded
                        && self.attempt_count < 5
                    )
                )
            }
            to Pending
            emit DueClaimEligible
        }

        transition ClassifyDuePendingReclaimExhausted {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.due_at_utc_ms <= now_utc_ms
                && self.misfire_deadline_utc_ms < now_utc_ms
                && admission_evidence != AdmissionEvidence::Unrecorded
                && self.attempt_count >= 5
            }
            to Pending
            emit DueReclaimExhausted
        }

        transition ClassifyDueClaimedLeaseExpired {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && self.lease_expires_at_utc_ms != None
                && self.lease_expires_at_utc_ms.get("value") <= now_utc_ms
            }
            to Claimed
            emit DueLeaseExpired
        }

        transition ClassifyDueDispatchingLeaseExpired {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::Dispatching
                && self.lease_expires_at_utc_ms != None
                && self.lease_expires_at_utc_ms.get("value") <= now_utc_ms
            }
            to Dispatching
            emit DueLeaseExpired
        }

        transition ClassifyDueAwaitingCompletionLeaseExpired {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::AwaitingCompletion
                && self.lease_expires_at_utc_ms != None
                && self.lease_expires_at_utc_ms.get("value") <= now_utc_ms
            }
            to AwaitingCompletion
            emit DueLeaseExpired
        }

        transition ClassifyDueClaimedLeaseCurrent {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && (
                    self.lease_expires_at_utc_ms == None
                    || now_utc_ms < self.lease_expires_at_utc_ms.get("value")
                )
            }
            to Claimed
            emit DueNoAction
        }

        transition ClassifyDueDispatchingLeaseCurrent {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::Dispatching
                && (
                    self.lease_expires_at_utc_ms == None
                    || now_utc_ms < self.lease_expires_at_utc_ms.get("value")
                )
            }
            to Dispatching
            emit DueNoAction
        }

        transition ClassifyDueAwaitingCompletionLeaseCurrent {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::AwaitingCompletion
                && (
                    self.lease_expires_at_utc_ms == None
                    || now_utc_ms < self.lease_expires_at_utc_ms.get("value")
                )
            }
            to AwaitingCompletion
            emit DueNoAction
        }

        transition ClassifyDueCompletedNoAction {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard { self.lifecycle_phase == Phase::Completed }
            to Completed
            emit DueNoAction
        }

        transition ClassifyDueSkippedNoAction {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard { self.lifecycle_phase == Phase::Skipped }
            to Skipped
            emit DueNoAction
        }

        transition ClassifyDueMisfiredNoAction {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard { self.lifecycle_phase == Phase::Misfired }
            to Misfired
            emit DueNoAction
        }

        transition ClassifyDueSupersededNoAction {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard { self.lifecycle_phase == Phase::Superseded }
            to Superseded
            emit DueNoAction
        }

        transition ClassifyDueDeliveryFailedNoAction {
            on input ClassifyDue { now_utc_ms, admission_evidence }
            guard { self.lifecycle_phase == Phase::DeliveryFailed }
            to DeliveryFailed
            emit DueNoAction
        }

        // --- Terminality classification ---
        //
        // The terminality verdict over the machine-owned lifecycle_phase is a
        // machine fact. The shell drives this input over the occurrence's
        // recovered state and mirrors the emitted `terminal`. Each transition
        // self-loops in its phase (classification never mutates lifecycle
        // state). The terminal phase set here is exactly `terminal [Completed,
        // Skipped, Misfired, Superseded, DeliveryFailed]` declared above.

        transition ClassifyOccurrenceTerminalityTerminal {
            per_phase [Completed, Skipped, Misfired, Superseded, DeliveryFailed]
            on input ClassifyOccurrenceTerminality {}
            update {}
            to Pending
            emit OccurrenceTerminalityClassified { terminal: true }
        }

        transition ClassifyOccurrenceTerminalityLive {
            per_phase [Pending, Claimed, Dispatching, AwaitingCompletion]
            on input ClassifyOccurrenceTerminality {}
            update {}
            to Pending
            emit OccurrenceTerminalityClassified { terminal: false }
        }

        // --- Claimed-occurrence pre-dispatch disposition ---
        //
        // The driver claims due occurrences and then, before dispatching,
        // reconciles each claim against the latest owning-schedule facts. The
        // schedule's current phase and revision are pure observations the
        // driver extracts; the occurrence authority owns whether the claim is
        // frozen (schedule paused), superseded (schedule deleted or the claim's
        // revision is stale), ready, or references an impossible future
        // revision. These are pure classifications in the Claimed phase.

        transition ClassifyClaimedDispatchDispositionFutureRevision {
            on input ClassifyClaimedDispatchDisposition { schedule_phase, current_schedule_revision }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && current_schedule_revision < self.schedule_revision
            }
            to Claimed
            emit ClaimedDispatchDispositionClassified {
                disposition: ClaimedDispatchDisposition::FutureRevision,
                superseded_by_revision: None
            }
        }

        transition ClassifyClaimedDispatchDispositionFrozen {
            on input ClassifyClaimedDispatchDisposition { schedule_phase, current_schedule_revision }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && current_schedule_revision >= self.schedule_revision
                && schedule_phase == ClaimedDispatchSchedulePhase::Paused
            }
            to Claimed
            emit ClaimedDispatchDispositionClassified {
                disposition: ClaimedDispatchDisposition::Frozen,
                superseded_by_revision: None
            }
        }

        transition ClassifyClaimedDispatchDispositionSupersedeDeleted {
            on input ClassifyClaimedDispatchDisposition { schedule_phase, current_schedule_revision }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && current_schedule_revision >= self.schedule_revision
                && schedule_phase == ClaimedDispatchSchedulePhase::Deleted
            }
            to Claimed
            emit ClaimedDispatchDispositionClassified {
                disposition: ClaimedDispatchDisposition::Supersede,
                superseded_by_revision: Some(current_schedule_revision)
            }
        }

        transition ClassifyClaimedDispatchDispositionSupersedeStale {
            on input ClassifyClaimedDispatchDisposition { schedule_phase, current_schedule_revision }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && schedule_phase == ClaimedDispatchSchedulePhase::Active
                && self.schedule_revision < current_schedule_revision
            }
            to Claimed
            emit ClaimedDispatchDispositionClassified {
                disposition: ClaimedDispatchDisposition::Supersede,
                superseded_by_revision: Some(current_schedule_revision)
            }
        }

        transition ClassifyClaimedDispatchDispositionReady {
            on input ClassifyClaimedDispatchDisposition { schedule_phase, current_schedule_revision }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && schedule_phase == ClaimedDispatchSchedulePhase::Active
                && self.schedule_revision == current_schedule_revision
            }
            to Claimed
            emit ClaimedDispatchDispositionClassified {
                disposition: ClaimedDispatchDisposition::Ready,
                superseded_by_revision: None
            }
        }

        // --- Post-completion supersession disposition ---
        //
        // After a dispatched occurrence's delivery completes, the driver
        // reconciles it against the latest owning-schedule facts before
        // terminalizing on the delivery result. The schedule's current phase and
        // revision are pure observations the driver extracts; the occurrence
        // authority owns whether the completed delivery is superseded (the
        // schedule was deleted, or the claim is for a revision behind the
        // schedule's current revision) or should proceed. Unlike the pre-dispatch
        // disposition, a paused schedule does NOT supersede an already-completed
        // delivery. These are pure classifications in the live post-dispatch
        // phases (the occurrence is in AwaitingCompletion when delivery resolves).

        transition ClassifyCompletionSupersessionDeleted {
            on input ClassifyCompletionSupersession { schedule_phase, current_schedule_revision }
            guard {
                self.lifecycle_phase == Phase::AwaitingCompletion
                && schedule_phase == ClaimedDispatchSchedulePhase::Deleted
            }
            to AwaitingCompletion
            emit CompletionSupersessionClassified {
                disposition: CompletionSupersessionDisposition::Supersede,
                superseded_by_revision: Some(current_schedule_revision)
            }
        }

        transition ClassifyCompletionSupersessionStale {
            on input ClassifyCompletionSupersession { schedule_phase, current_schedule_revision }
            guard {
                self.lifecycle_phase == Phase::AwaitingCompletion
                && schedule_phase != ClaimedDispatchSchedulePhase::Deleted
                && self.schedule_revision < current_schedule_revision
            }
            to AwaitingCompletion
            emit CompletionSupersessionClassified {
                disposition: CompletionSupersessionDisposition::Supersede,
                superseded_by_revision: Some(current_schedule_revision)
            }
        }

        transition ClassifyCompletionSupersessionProceed {
            on input ClassifyCompletionSupersession { schedule_phase, current_schedule_revision }
            guard {
                self.lifecycle_phase == Phase::AwaitingCompletion
                && schedule_phase != ClaimedDispatchSchedulePhase::Deleted
                && self.schedule_revision >= current_schedule_revision
            }
            to AwaitingCompletion
            emit CompletionSupersessionClassified {
                disposition: CompletionSupersessionDisposition::Proceed,
                superseded_by_revision: None
            }
        }

        // 0.7.2 D2a: the waiter's occurrence snapshot can already be
        // Superseded when delete/update supersession landed between dispatch
        // and completion. The classification stays total: the authority
        // answers AlreadySuperseded (no superseding revision — the recorded
        // supersession on this occurrence is the truth) instead of refusing
        // to classify. The driver then delivers the completion outcome as a
        // late-arrival record rather than a fresh terminal transition.
        transition ClassifyCompletionSupersessionAlreadySuperseded {
            on input ClassifyCompletionSupersession { schedule_phase, current_schedule_revision }
            guard { self.lifecycle_phase == Phase::Superseded }
            update {}
            to Superseded
            emit CompletionSupersessionClassified {
                disposition: CompletionSupersessionDisposition::AlreadySuperseded,
                superseded_by_revision: None
            }
        }

        // --- Target snapshot sync ---
        //
        // Materialized session binding changes the dispatch target. Keep that
        // target-binding fact behind generated occurrence authority; the shell
        // writes the full target snapshot only after this input is accepted.

        transition SyncTargetSnapshotPending {
            on input SyncTargetSnapshot { target_binding_key, target_materialized_session_id }
            guard { self.lifecycle_phase == Phase::Pending }
            // Reclaim can return an admitted fire here. Its session
            // remains pinned even if another fire set the schedule default.
            guard "preserves_recorded_session" {
                self.target_materialized_session_id == None
                || (
                    self.target_materialized_session_id == target_materialized_session_id
                    && self.target_binding_key == target_binding_key
                )
            }
            update {
                self.target_binding_key = target_binding_key;
                self.target_materialized_session_id = target_materialized_session_id;
            }
            to Pending
        }

        transition SyncTargetSnapshotClaimed {
            on input SyncTargetSnapshot { target_binding_key, target_materialized_session_id }
            guard { self.lifecycle_phase == Phase::Claimed }
            // Reclaim can return an admitted fire here. Its session
            // remains pinned even if another fire set the schedule default.
            guard "preserves_recorded_session" {
                self.target_materialized_session_id == None
                || (
                    self.target_materialized_session_id == target_materialized_session_id
                    && self.target_binding_key == target_binding_key
                )
            }
            update {
                self.target_binding_key = target_binding_key;
                self.target_materialized_session_id = target_materialized_session_id;
            }
            to Claimed
        }

        // A dispatch that materialized its session target records that
        // session, once: only while the occurrence is still unbound, or as an
        // exact replay of the recorded binding. Rebinding a dispatching
        // occurrence is refused. The shell builds the recorded snapshot from
        // the occurrence's own target, so a dispatch never retargets.
        transition SyncTargetSnapshotDispatching {
            on input SyncTargetSnapshot { target_binding_key, target_materialized_session_id }
            guard { self.lifecycle_phase == Phase::Dispatching }
            guard "binds_a_materialized_session" { target_materialized_session_id != None }
            guard "records_once_or_replays" {
                self.target_materialized_session_id == None
                || (
                    self.target_materialized_session_id == target_materialized_session_id
                    && self.target_binding_key == target_binding_key
                )
            }
            update {
                self.target_binding_key = target_binding_key;
                self.target_materialized_session_id = target_materialized_session_id;
            }
            to Dispatching
        }

        // --- Receipt/result projection ---

        transition RecordReceiptPending {
            on input RecordReceipt { correlation_id, detail, materialized_session_id, runtime_outcome_key }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.receipt_stage != None
                && self.receipt_recorded_at_utc_ms != None
                && self.receipt_detail == detail
                && self.delivery_correlation_id == correlation_id
                && self.target_materialized_session_id == materialized_session_id
            }
            update {
                self.last_receipt_recorded_at_utc_ms = self.receipt_recorded_at_utc_ms;
                self.last_receipt_attempt = Some(self.attempt_count);
                self.last_receipt_stage = self.receipt_stage;
                self.last_receipt_failure_class = self.receipt_failure_class;
                self.last_receipt_detail = detail;
                self.last_receipt_correlation_id = correlation_id;
                self.last_receipt_materialized_session_id = materialized_session_id;
                self.runtime_outcome_key = runtime_outcome_key;
            }
            to Pending
        }

        transition RecordReceiptClaimed {
            on input RecordReceipt { correlation_id, detail, materialized_session_id, runtime_outcome_key }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && self.receipt_stage != None
                && self.receipt_recorded_at_utc_ms != None
                && self.receipt_detail == detail
                && self.delivery_correlation_id == correlation_id
                && self.target_materialized_session_id == materialized_session_id
            }
            update {
                self.last_receipt_recorded_at_utc_ms = self.receipt_recorded_at_utc_ms;
                self.last_receipt_attempt = Some(self.attempt_count);
                self.last_receipt_stage = self.receipt_stage;
                self.last_receipt_failure_class = self.receipt_failure_class;
                self.last_receipt_detail = detail;
                self.last_receipt_correlation_id = correlation_id;
                self.last_receipt_materialized_session_id = materialized_session_id;
                self.runtime_outcome_key = runtime_outcome_key;
            }
            to Claimed
        }

        transition RecordReceiptDispatching {
            on input RecordReceipt { correlation_id, detail, materialized_session_id, runtime_outcome_key }
            guard {
                self.lifecycle_phase == Phase::Dispatching
                && self.receipt_stage != None
                && self.receipt_recorded_at_utc_ms != None
                && self.receipt_detail == detail
                && self.delivery_correlation_id == correlation_id
                && self.target_materialized_session_id == materialized_session_id
            }
            update {
                self.last_receipt_recorded_at_utc_ms = self.receipt_recorded_at_utc_ms;
                self.last_receipt_attempt = Some(self.attempt_count);
                self.last_receipt_stage = self.receipt_stage;
                self.last_receipt_failure_class = self.receipt_failure_class;
                self.last_receipt_detail = detail;
                self.last_receipt_correlation_id = correlation_id;
                self.last_receipt_materialized_session_id = materialized_session_id;
                self.runtime_outcome_key = runtime_outcome_key;
            }
            to Dispatching
        }

        transition RecordReceiptAwaitingCompletion {
            on input RecordReceipt { correlation_id, detail, materialized_session_id, runtime_outcome_key }
            guard {
                self.lifecycle_phase == Phase::AwaitingCompletion
                && self.receipt_stage != None
                && self.receipt_recorded_at_utc_ms != None
                && self.receipt_detail == detail
                && self.delivery_correlation_id == correlation_id
                && self.target_materialized_session_id == materialized_session_id
            }
            update {
                self.last_receipt_recorded_at_utc_ms = self.receipt_recorded_at_utc_ms;
                self.last_receipt_attempt = Some(self.attempt_count);
                self.last_receipt_stage = self.receipt_stage;
                self.last_receipt_failure_class = self.receipt_failure_class;
                self.last_receipt_detail = detail;
                self.last_receipt_correlation_id = correlation_id;
                self.last_receipt_materialized_session_id = materialized_session_id;
                self.runtime_outcome_key = runtime_outcome_key;
            }
            to AwaitingCompletion
        }

        transition RecordReceiptCompleted {
            on input RecordReceipt { correlation_id, detail, materialized_session_id, runtime_outcome_key }
            guard {
                self.lifecycle_phase == Phase::Completed
                && self.receipt_stage != None
                && self.receipt_recorded_at_utc_ms != None
                && self.receipt_detail == detail
                && self.delivery_correlation_id == correlation_id
                && self.target_materialized_session_id == materialized_session_id
            }
            update {
                self.last_receipt_recorded_at_utc_ms = self.receipt_recorded_at_utc_ms;
                self.last_receipt_attempt = Some(self.attempt_count);
                self.last_receipt_stage = self.receipt_stage;
                self.last_receipt_failure_class = self.receipt_failure_class;
                self.last_receipt_detail = detail;
                self.last_receipt_correlation_id = correlation_id;
                self.last_receipt_materialized_session_id = materialized_session_id;
                self.runtime_outcome_key = runtime_outcome_key;
            }
            to Completed
        }

        transition RecordReceiptSkipped {
            on input RecordReceipt { correlation_id, detail, materialized_session_id, runtime_outcome_key }
            guard {
                self.lifecycle_phase == Phase::Skipped
                && self.receipt_stage != None
                && self.receipt_recorded_at_utc_ms != None
                && self.receipt_detail == detail
                && self.delivery_correlation_id == correlation_id
                && self.target_materialized_session_id == materialized_session_id
            }
            update {
                self.last_receipt_recorded_at_utc_ms = self.receipt_recorded_at_utc_ms;
                self.last_receipt_attempt = Some(self.attempt_count);
                self.last_receipt_stage = self.receipt_stage;
                self.last_receipt_failure_class = self.receipt_failure_class;
                self.last_receipt_detail = detail;
                self.last_receipt_correlation_id = correlation_id;
                self.last_receipt_materialized_session_id = materialized_session_id;
                self.runtime_outcome_key = runtime_outcome_key;
            }
            to Skipped
        }

        transition RecordReceiptMisfired {
            on input RecordReceipt { correlation_id, detail, materialized_session_id, runtime_outcome_key }
            guard {
                self.lifecycle_phase == Phase::Misfired
                && self.receipt_stage != None
                && self.receipt_recorded_at_utc_ms != None
                && self.receipt_detail == detail
                && self.delivery_correlation_id == correlation_id
                && self.target_materialized_session_id == materialized_session_id
            }
            update {
                self.last_receipt_recorded_at_utc_ms = self.receipt_recorded_at_utc_ms;
                self.last_receipt_attempt = Some(self.attempt_count);
                self.last_receipt_stage = self.receipt_stage;
                self.last_receipt_failure_class = self.receipt_failure_class;
                self.last_receipt_detail = detail;
                self.last_receipt_correlation_id = correlation_id;
                self.last_receipt_materialized_session_id = materialized_session_id;
                self.runtime_outcome_key = runtime_outcome_key;
            }
            to Misfired
        }

        transition RecordReceiptSuperseded {
            on input RecordReceipt { correlation_id, detail, materialized_session_id, runtime_outcome_key }
            guard {
                self.lifecycle_phase == Phase::Superseded
                && self.receipt_stage != None
                && self.receipt_recorded_at_utc_ms != None
                && self.receipt_detail == detail
                && self.delivery_correlation_id == correlation_id
                && self.target_materialized_session_id == materialized_session_id
            }
            update {
                self.last_receipt_recorded_at_utc_ms = self.receipt_recorded_at_utc_ms;
                self.last_receipt_attempt = Some(self.attempt_count);
                self.last_receipt_stage = self.receipt_stage;
                self.last_receipt_failure_class = self.receipt_failure_class;
                self.last_receipt_detail = detail;
                self.last_receipt_correlation_id = correlation_id;
                self.last_receipt_materialized_session_id = materialized_session_id;
                self.runtime_outcome_key = runtime_outcome_key;
            }
            to Superseded
        }

        transition RecordReceiptDeliveryFailed {
            on input RecordReceipt { correlation_id, detail, materialized_session_id, runtime_outcome_key }
            guard {
                self.lifecycle_phase == Phase::DeliveryFailed
                && self.receipt_stage != None
                && self.receipt_recorded_at_utc_ms != None
                && self.receipt_detail == detail
                && self.delivery_correlation_id == correlation_id
                && self.target_materialized_session_id == materialized_session_id
            }
            update {
                self.last_receipt_recorded_at_utc_ms = self.receipt_recorded_at_utc_ms;
                self.last_receipt_attempt = Some(self.attempt_count);
                self.last_receipt_stage = self.receipt_stage;
                self.last_receipt_failure_class = self.receipt_failure_class;
                self.last_receipt_detail = detail;
                self.last_receipt_correlation_id = correlation_id;
                self.last_receipt_materialized_session_id = materialized_session_id;
                self.runtime_outcome_key = runtime_outcome_key;
            }
            to DeliveryFailed
        }

        // --- Claim ---

        // An occurrence with no recorded admission claims inside its misfire
        // window, as before. One whose earlier attempt recorded only its
        // dispatch start also claims so inside the window: the ordinary
        // redelivery deduplicates against an input the target admitted.
        transition ClaimPending {
            on input Claim { owner_id, at_utc_ms, lease_expires_at_utc_ms, claim_token, direct_mob_member, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.due_at_utc_ms <= at_utc_ms
                && at_utc_ms <= self.misfire_deadline_utc_ms
                && admission_evidence != AdmissionEvidence::Accepted
            }
            update {
                self.busy_lookup_only = false;
                self.unproven_in_window = admission_evidence == AdmissionEvidence::Started;
                // An old never-claimed plan can still start under the new
                // protocol. A previously attempted legacy row cannot prove
                // what happened before a crash, even if receipts are gone.
                self.member_begin_permitted = self.member_begin_permitted
                    || (direct_mob_member && self.attempt_count == 0
                        && admission_evidence == AdmissionEvidence::Unrecorded);
                self.resident_binding_open = admission_evidence == AdmissionEvidence::Unrecorded && self.resident_session_id == None;
                self.claimed_by = Some(owner_id);
                self.lease_expires_at_utc_ms = Some(lease_expires_at_utc_ms);
                self.claimed_at_utc_ms = Some(at_utc_ms);
                self.claim_token = Some(claim_token);
                self.delivery_correlation_id = None;
                self.receipt_recorded_at_utc_ms = None;
                self.last_receipt_recorded_at_utc_ms = None;
                self.last_receipt_attempt = None;
                self.last_receipt_stage = None;
                self.last_receipt_failure_class = None;
                self.last_receipt_detail = None;
                self.last_receipt_correlation_id = None;
                self.last_receipt_materialized_session_id = None;
                self.runtime_outcome_key = None;
                self.receipt_stage = None;
                self.receipt_failure_class = None;
                self.receipt_detail = None;
                self.failure_class = None;
                self.failure_detail = None;
                self.dispatched_at_utc_ms = None;
                self.completed_at_utc_ms = None;
                self.attempt_count += 1;
            }
            to Claimed
            emit Claimed
        }

        // An earlier attempt's admission is recorded: the claim reclaims the
        // occurrence inside its window and past its misfire deadline, up to
        // five attempts. The driver redelivers it without a fresh admission,
        // and the occurrence ends with that input's own outcome.
        transition ClaimPendingAfterAdmission {
            on input Claim { owner_id, at_utc_ms, lease_expires_at_utc_ms, claim_token, direct_mob_member, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.due_at_utc_ms <= at_utc_ms
                && admission_evidence == AdmissionEvidence::Accepted
                && (at_utc_ms <= self.misfire_deadline_utc_ms || self.attempt_count < 5)
            }
            update {
                self.busy_lookup_only = false;
                self.unproven_in_window = false;
                self.resident_binding_open = false;
                self.claimed_by = Some(owner_id);
                self.lease_expires_at_utc_ms = Some(lease_expires_at_utc_ms);
                self.claimed_at_utc_ms = Some(at_utc_ms);
                self.claim_token = Some(claim_token);
                self.delivery_correlation_id = None;
                self.receipt_recorded_at_utc_ms = None;
                self.last_receipt_recorded_at_utc_ms = None;
                self.last_receipt_attempt = None;
                self.last_receipt_stage = None;
                self.last_receipt_failure_class = None;
                self.last_receipt_detail = None;
                self.last_receipt_correlation_id = None;
                self.last_receipt_materialized_session_id = None;
                self.runtime_outcome_key = None;
                self.receipt_stage = None;
                self.receipt_failure_class = None;
                self.receipt_detail = None;
                self.failure_class = None;
                self.failure_detail = None;
                self.dispatched_at_utc_ms = None;
                self.completed_at_utc_ms = None;
                self.attempt_count += 1;
            }
            to Claimed
            emit Claimed
            emit ReclaimedAfterAdmission
        }

        // Only an earlier attempt's dispatch start is recorded, and the
        // misfire deadline passed: the claim reclaims the occurrence, up to
        // five attempts, so the driver can ask the target whether it admitted
        // the delivery. A target that never did ends it Misfired
        // (ResolveUnprovenLateNotAdmitted); nothing is delivered fresh.
        transition ClaimPendingAfterUnprovenDispatch {
            on input Claim { owner_id, at_utc_ms, lease_expires_at_utc_ms, claim_token, direct_mob_member, admission_evidence }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.due_at_utc_ms <= at_utc_ms
                && admission_evidence == AdmissionEvidence::Started
                && self.misfire_deadline_utc_ms < at_utc_ms
                && self.attempt_count < 5
            }
            update {
                self.busy_lookup_only = false;
                self.unproven_in_window = false;
                self.resident_binding_open = false;
                self.claimed_by = Some(owner_id);
                self.lease_expires_at_utc_ms = Some(lease_expires_at_utc_ms);
                self.claimed_at_utc_ms = Some(at_utc_ms);
                self.claim_token = Some(claim_token);
                self.delivery_correlation_id = None;
                self.receipt_recorded_at_utc_ms = None;
                self.last_receipt_recorded_at_utc_ms = None;
                self.last_receipt_attempt = None;
                self.last_receipt_stage = None;
                self.last_receipt_failure_class = None;
                self.last_receipt_detail = None;
                self.last_receipt_correlation_id = None;
                self.last_receipt_materialized_session_id = None;
                self.runtime_outcome_key = None;
                self.receipt_stage = None;
                self.receipt_failure_class = None;
                self.receipt_detail = None;
                self.failure_class = None;
                self.failure_detail = None;
                self.dispatched_at_utc_ms = None;
                self.completed_at_utc_ms = None;
                self.attempt_count += 1;
            }
            to Claimed
            emit Claimed
            emit ReclaimedAfterUnprovenDispatch
        }

        // --- Dispatch ---

        transition DispatchStartedFromClaimed {
            on input DispatchStarted { correlation_id, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Claimed }
            update {
                self.delivery_correlation_id = correlation_id;
                self.dispatched_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DispatchStarted);
                self.receipt_failure_class = None;
                self.receipt_detail = None;
            }
            to Dispatching
            emit DispatchStarted
        }

        // A schedule change can supersede an in-flight request before
        // the target returns its admission. Preserve the sweep's receipt.
        // The waiter still observes the result as a late completion.
        transition DispatchAcceptedAfterSupersession {
            on input DispatchAccepted { admission_outcome, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            update {}
            to Superseded
        }

        transition DispatchAcceptedFromDispatching {
            on input DispatchAccepted { admission_outcome, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Dispatching
                && self.delivery_correlation_id != None
            }
            guard "admission_accepted" {
                admission_outcome == DeliveryAdmissionOutcome::Accepted
            }
            update {
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DispatchAccepted);
                self.receipt_failure_class = None;
                self.receipt_detail = None;
            }
            to Dispatching
            emit DispatchAccepted
        }

        // A deduplicated admission proves that the target admitted this
        // occurrence's stable delivery identity once, not what that input
        // then did. The occurrence waits for that input's outcome exactly as
        // an accepted admission does: it stays Dispatching, and its terminal
        // comes only from the existing input's own terminal outcome. The
        // receipt keeps the dedup, through the admission outcome the driver
        // records with this transition.
        transition DispatchDeduplicatedFromDispatching {
            on input DispatchAccepted { admission_outcome, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Dispatching
                && self.delivery_correlation_id != None
            }
            guard "admission_deduplicated" {
                admission_outcome == DeliveryAdmissionOutcome::Deduplicated
            }
            update {
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DispatchAccepted);
                self.receipt_failure_class = None;
                self.receipt_detail = None;
            }
            to Dispatching
            emit DispatchAccepted
        }

        // --- Await completion ---

        transition AwaitCompletionFromDispatching {
            on input AwaitCompletion { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Dispatching }
            update {
                self.dispatched_at_utc_ms = Some(at_utc_ms);
            }
            to AwaitingCompletion
            emit AwaitingCompletion
        }

        // 0.7.2 D2a: a Supersede can land between the driver's
        // DispatchStarted commit and its AwaitCompletion commit (schedule
        // delete/update revokes the in-flight claim at commit time). The
        // dispatch already happened; the await marker on an
        // already-superseded occurrence is a benign no-op, not a guard
        // rejection. The waiter still runs and its resolution lands as a
        // typed late-arrival record below.
        transition AwaitCompletionAfterSupersession {
            on input AwaitCompletion { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            update {}
            to Superseded
        }

        // --- Complete ---

        transition CompleteFromDispatchingOrAwaiting {
            on input Complete { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            update {
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Completed);
                self.receipt_failure_class = None;
                self.receipt_detail = None;
            }
            to Completed
            emit Completed
        }

        transition RuntimeCompletionCompleted {
            on input ResolveRuntimeCompletion { outcome, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "runtime_outcome_completed" { outcome == RuntimeCompletionOutcome::Completed }
            update {
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Completed);
                self.receipt_failure_class = None;
                self.receipt_detail = None;
            }
            to Completed
            emit Completed
        }

        transition RuntimeCompletionRuntimeRejected {
            on input ResolveRuntimeCompletion { outcome, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "runtime_outcome_rejected" {
                outcome == RuntimeCompletionOutcome::CallbackPending
                || outcome == RuntimeCompletionOutcome::Cancelled
                || outcome == RuntimeCompletionOutcome::Abandoned
            }
            update {
                self.failure_class = Some(OccurrenceFailureClass::RuntimeRejected);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::RuntimeRejected);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        transition RuntimeCompletionTransportError {
            on input ResolveRuntimeCompletion { outcome, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "runtime_outcome_transport_error" { outcome == RuntimeCompletionOutcome::RuntimeTerminated }
            update {
                self.failure_class = Some(OccurrenceFailureClass::TransportError);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::TransportError);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        transition RuntimeCompletionInternalError {
            on input ResolveRuntimeCompletion { outcome, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "runtime_outcome_internal_error" { outcome == RuntimeCompletionOutcome::FinalizationFailed }
            update {
                self.failure_class = Some(OccurrenceFailureClass::InternalError);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::InternalError);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        transition DeliveryCompletionFailureTransportError {
            on input ResolveDeliveryCompletionFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "completion_future_failed" {
                reason == DeliveryCompletionFailureReason::CompletionFutureFailed
            }
            update {
                self.failure_class = Some(OccurrenceFailureClass::TransportError);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::TransportError);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        transition DeliveryCompletionFailureInternalError {
            on input ResolveDeliveryCompletionFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "runtime_completion_authority_absent" {
                reason == DeliveryCompletionFailureReason::RuntimeCompletionChannelClosed
                || reason == DeliveryCompletionFailureReason::RuntimeCompletionAuthorityUnavailable
                || reason == DeliveryCompletionFailureReason::RuntimeCompletionHandleMissing
            }
            update {
                self.failure_class = Some(OccurrenceFailureClass::InternalError);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::InternalError);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        transition DeliveryFailureTargetMaterializationFailed {
            on input ResolveDeliveryFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Claimed || self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "target_materialization_failed" { reason == DeliveryFailureReason::TargetMaterializationFailed }
            update {
                self.failure_class = Some(OccurrenceFailureClass::TargetMaterializationFailed);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::TargetMaterializationFailed);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        transition DeliveryFailureTargetMissing {
            on input ResolveDeliveryFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Claimed || self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "target_missing" { reason == DeliveryFailureReason::TargetMissing }
            update {
                self.failure_class = Some(OccurrenceFailureClass::TargetMissing);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::TargetMissing);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        transition DeliveryFailureTargetBusy {
            on input ResolveDeliveryFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Claimed || self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "target_busy" { reason == DeliveryFailureReason::TargetBusy }
            update {
                self.failure_class = Some(OccurrenceFailureClass::TargetBusy);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::TargetBusy);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        transition DeliveryFailureRuntimeRejected {
            on input ResolveDeliveryFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Claimed || self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "runtime_rejected" { reason == DeliveryFailureReason::RuntimeRejected }
            update {
                self.failure_class = Some(OccurrenceFailureClass::RuntimeRejected);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::RuntimeRejected);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        transition DeliveryFailureMobRejected {
            on input ResolveDeliveryFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Claimed || self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "mob_rejected" { reason == DeliveryFailureReason::MobRejected }
            update {
                self.failure_class = Some(OccurrenceFailureClass::MobRejected);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::MobRejected);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        transition DeliveryFailureTransportError {
            on input ResolveDeliveryFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Claimed || self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "transport_error" { reason == DeliveryFailureReason::TransportError }
            update {
                self.failure_class = Some(OccurrenceFailureClass::TransportError);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::TransportError);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        transition DeliveryFailureInternalError {
            on input ResolveDeliveryFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Claimed || self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "internal_error" { reason == DeliveryFailureReason::InternalError }
            update {
                self.failure_class = Some(OccurrenceFailureClass::InternalError);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::InternalError);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        // A governed host fires a schedule only under the agent whose mandate
        // commissioned it; any other host refuses the fire before delivery.
        transition DeliveryFailureScheduleMandateUnavailable {
            on input ResolveDeliveryFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Claimed || self.lifecycle_phase == Phase::Dispatching || self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "schedule_mandate_unavailable" { reason == DeliveryFailureReason::ScheduleMandateUnavailable }
            update {
                self.failure_class = Some(OccurrenceFailureClass::ScheduleMandateUnavailable);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::ScheduleMandateUnavailable);
                self.receipt_detail = detail;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        // --- Target probe resolution ---
        //
        // Shells report typed target observations; occurrence authority owns
        // the policy decision that turns them into delivery admission,
        // skipped terminality, or misfired terminality.

        transition TargetProbeReadyClaimed {
            on input ResolveTargetProbe { outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member }
            guard { self.lifecycle_phase == Phase::Claimed }
            guard "ready" { outcome == OccurrenceTargetProbeOutcome::Ready }
            to Claimed
        }

        transition TargetProbeBusyAllowedByPolicy {
            on input ResolveTargetProbe { outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member }
            guard { self.lifecycle_phase == Phase::Claimed }
            guard "busy" { outcome == OccurrenceTargetProbeOutcome::Busy }
            guard "allow_concurrent" { self.overlap_policy == OverlapPolicy::AllowConcurrent }
            to Claimed
        }

        // A redelivery the claim named (a recorded admission, or a recorded
        // dispatch start past the misfire deadline) starts no new run: it may
        // only find the earlier admission, whose input can be what keeps the
        // target busy. The overlap policy does not end it.
        transition TargetProbeBusyExistingRedelivery {
            on input ResolveTargetProbe { outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member }
            guard { self.lifecycle_phase == Phase::Claimed }
            guard "busy" { outcome == OccurrenceTargetProbeOutcome::Busy }
            guard "skip_if_running" { self.overlap_policy == OverlapPolicy::SkipIfRunning }
            guard "existing_redelivery" {
                redelivery != ClaimRedelivery::Ordinary
                || (self.unproven_in_window == false
                    && (self.resident_session_id != None
                        || (resident_identity && self.resident_binding_open == false)))
            }
            to Claimed
        }

        // The running input may be the one whose admission reply was lost.
        // No new work is permitted on this busy target.
        transition TargetProbeBusyCheckAdmission {
            on input ResolveTargetProbe { outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member }
            guard { self.lifecycle_phase == Phase::Claimed }
            guard "busy" { outcome == OccurrenceTargetProbeOutcome::Busy }
            guard "skip_if_running" { self.overlap_policy == OverlapPolicy::SkipIfRunning }
            guard "unproven_retry" {
                redelivery == ClaimRedelivery::Ordinary && self.unproven_in_window
            }
            update { self.busy_lookup_only = true; }
            to Claimed
            emit CheckBusyAdmission
        }

        transition TargetProbeBusySkipByPolicy {
            on input ResolveTargetProbe { outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member }
            guard { self.lifecycle_phase == Phase::Claimed }
            guard "busy" { outcome == OccurrenceTargetProbeOutcome::Busy }
            guard "skip_if_running" { self.overlap_policy == OverlapPolicy::SkipIfRunning }
            guard "ordinary_claim" {
                redelivery == ClaimRedelivery::Ordinary
                && self.unproven_in_window == false
                && self.resident_session_id == None
                && (resident_identity == false || self.resident_binding_open)
            }
            update {
                self.failure_detail = detail;
                self.failure_class = Some(OccurrenceFailureClass::TargetBusy);
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Skipped);
                self.receipt_failure_class = Some(OccurrenceFailureClass::TargetBusy);
                self.receipt_detail = detail;
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
            }
            to Skipped
            emit Skipped
        }

        // The current projection cannot speak for a prior resident
        // dispatch. This includes pre-pin rows: receipt evidence closes
        // the binding permit even when the earlier session is unknown.
        // Let dispatch observe the ledger or defer if custody is unknown.
        transition TargetProbeMissingBoundResident {
            on input ResolveTargetProbe { outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member }
            guard { self.lifecycle_phase == Phase::Claimed }
            guard "missing" { outcome == OccurrenceTargetProbeOutcome::Missing }
            guard "resident_recovery" {
                self.resident_session_id != None
                || (resident_identity && self.resident_binding_open == false)
            }
            to Claimed
        }

        // A member can retire after its Mob admitted the send. The current
        // roster then says nothing about that admission's outcome. Keep the
        // claim for a read of the original record under its delivery key.
        transition TargetProbeMissingAdmittedMember {
            on input ResolveTargetProbe { outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member }
            guard { self.lifecycle_phase == Phase::Claimed }
            guard "missing" { outcome == OccurrenceTargetProbeOutcome::Missing }
            guard "no_resident_recovery" {
                self.resident_session_id == None
                && (resident_identity == false || self.resident_binding_open)
            }
            guard "admitted_member_send" {
                direct_mob_member && redelivery == ClaimRedelivery::AfterAdmission
            }
            to Claimed
        }

        transition TargetProbeMissingSkipByPolicy {
            on input ResolveTargetProbe { outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member }
            guard { self.lifecycle_phase == Phase::Claimed }
            guard "missing" { outcome == OccurrenceTargetProbeOutcome::Missing }
            guard "no_admitted_member_send" {
                direct_mob_member == false || redelivery != ClaimRedelivery::AfterAdmission
            }
            guard "no_resident_recovery" {
                self.resident_session_id == None
                && (resident_identity == false || self.resident_binding_open)
            }
            guard "skip_missing_target" { self.missing_target_policy == MissingTargetPolicy::Skip }
            update {
                self.failure_detail = detail;
                self.failure_class = Some(OccurrenceFailureClass::TargetMissing);
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Skipped);
                self.receipt_failure_class = Some(OccurrenceFailureClass::TargetMissing);
                self.receipt_detail = detail;
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
            }
            to Skipped
            emit Skipped
        }

        transition TargetProbeMissingMisfireByPolicy {
            on input ResolveTargetProbe { outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member }
            guard { self.lifecycle_phase == Phase::Claimed }
            guard "missing" { outcome == OccurrenceTargetProbeOutcome::Missing }
            guard "no_admitted_member_send" {
                direct_mob_member == false || redelivery != ClaimRedelivery::AfterAdmission
            }
            guard "no_resident_recovery" {
                self.resident_session_id == None
                && (resident_identity == false || self.resident_binding_open)
            }
            guard "mark_misfired_missing_target" { self.missing_target_policy == MissingTargetPolicy::MarkMisfired }
            update {
                self.failure_detail = detail;
                self.failure_class = Some(OccurrenceFailureClass::TargetMissing);
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Misfired);
                self.receipt_failure_class = Some(OccurrenceFailureClass::TargetMissing);
                self.receipt_detail = detail;
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
            }
            to Misfired
            emit Misfired
        }

        // --- Due misfire ---

        transition DueMisfirePending {
            on input ResolveDueMisfire { detail, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.due_at_utc_ms <= at_utc_ms
                && self.misfire_deadline_utc_ms < at_utc_ms
            }
            update {
                self.failure_detail = detail;
                self.failure_class = None;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Misfired);
                self.receipt_failure_class = None;
                self.receipt_detail = detail;
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
            }
            to Misfired
            emit Misfired
        }

        // --- Reclaims exhausted ---
        //
        // A Pending occurrence past its misfire deadline whose earlier
        // attempts recorded their dispatch and lost their executor five times.
        // Each arm requires that evidence, so a row with none fails closed.

        // The admission was recorded, and the input's outcome was never
        // observed: delivery_failed with lease_lost.
        transition ReclaimExhaustedAfterAdmission {
            on input ResolveReclaimExhausted { admission_evidence, detail, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.due_at_utc_ms <= at_utc_ms
                && self.misfire_deadline_utc_ms < at_utc_ms
                && self.attempt_count >= 5
                && admission_evidence == AdmissionEvidence::Accepted
            }
            update {
                self.failure_class = Some(OccurrenceFailureClass::LeaseLost);
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::DeliveryFailed);
                self.receipt_failure_class = Some(OccurrenceFailureClass::LeaseLost);
                self.receipt_detail = detail;
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
            }
            to DeliveryFailed
            emit DeliveryFailed
        }

        // Only the dispatch start was recorded, so the admission was never
        // proven: the occurrence ends as the misfire policy ends a late one.
        transition ReclaimExhaustedAfterUnprovenDispatch {
            on input ResolveReclaimExhausted { admission_evidence, detail, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.due_at_utc_ms <= at_utc_ms
                && self.misfire_deadline_utc_ms < at_utc_ms
                && self.attempt_count >= 5
                && admission_evidence == AdmissionEvidence::Started
            }
            update {
                self.failure_detail = detail;
                self.failure_class = None;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Misfired);
                self.receipt_failure_class = None;
                self.receipt_detail = detail;
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
            }
            to Misfired
            emit Misfired
        }

        // The target looked up the delivery key and found no matching
        // input. The busy probe therefore concerned other work.
        transition BusyNotAdmittedFromDispatching {
            on input ResolveBusyNotAdmitted { at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Dispatching
                && self.busy_lookup_only
                && self.overlap_policy == OverlapPolicy::SkipIfRunning
                && self.receipt_stage == Some(DeliveryReceiptStage::DispatchStarted)
            }
            update {
                self.failure_detail = Some("target busy");
                self.failure_class = Some(OccurrenceFailureClass::TargetBusy);
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Skipped);
                self.receipt_failure_class = Some(OccurrenceFailureClass::TargetBusy);
                self.receipt_detail = Some("target busy");
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
            }
            to Skipped
            emit Skipped
        }

        transition BusyNotAdmittedAfterSupersession {
            on input ResolveBusyNotAdmitted { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded && self.busy_lookup_only }
            update {}
            to Superseded
        }

        // --- Unproven late redelivery not admitted ---
        //
        // A reclaim past the misfire deadline whose only evidence is an
        // earlier dispatch start asked the target, and the target never
        // admitted the delivery: the occurrence ends Misfired, as the policy
        // ends a late one, and nothing was delivered. It requires that
        // evidence and the passed deadline, so it fails closed for an
        // admitted occurrence and inside the window.
        transition UnprovenLateNotAdmittedFromClaimed {
            on input ResolveUnprovenLateNotAdmitted { admission_evidence, detail, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && admission_evidence == AdmissionEvidence::Started
                && self.misfire_deadline_utc_ms < at_utc_ms
            }
            update {
                self.failure_detail = detail;
                self.failure_class = None;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Misfired);
                self.receipt_failure_class = None;
                self.receipt_detail = detail;
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
            }
            to Misfired
            emit Misfired
        }

        transition UnprovenLateNotAdmittedFromDispatching {
            on input ResolveUnprovenLateNotAdmitted { admission_evidence, detail, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Dispatching
                && admission_evidence == AdmissionEvidence::Started
                && self.misfire_deadline_utc_ms < at_utc_ms
            }
            update {
                self.failure_detail = detail;
                self.failure_class = None;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Misfired);
                self.receipt_failure_class = None;
                self.receipt_detail = detail;
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
            }
            to Misfired
            emit Misfired
        }

        // A sweep can win while the target checks an earlier dispatch.
        // A negative reply has no delivery outcome to record and cannot
        // replace the sweep's terminal receipt with a misfire.
        transition UnprovenLateNotAdmittedAfterSupersession {
            on input ResolveUnprovenLateNotAdmitted { admission_evidence, detail, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Superseded
                && admission_evidence == AdmissionEvidence::Started
                && self.misfire_deadline_utc_ms < at_utc_ms
            }
            update {}
            to Superseded
        }

        // --- Supersede ---

        transition SupersedePendingOrLive {
            on input Supersede { superseded_by_revision, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Pending
                || self.lifecycle_phase == Phase::Claimed
                || self.lifecycle_phase == Phase::Dispatching
                || self.lifecycle_phase == Phase::AwaitingCompletion
            }
            update {
                self.superseded_by_revision = Some(superseded_by_revision);
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Superseded);
                self.receipt_failure_class = None;
                self.receipt_detail = None;
            }
            to Superseded
            emit Superseded
            emit OccurrencesSuperseded { occurrence_id: self.occurrence_id, superseding_revision: superseded_by_revision }
        }

        // 0.7.2 D2a: idempotent no-op (precedent: DeleteDeleted in
        // ScheduleLifecycleMachine). A driver's supersession verdict can race
        // the schedule-commit supersession sweep; the second Supersede landing
        // on an already-superseded occurrence is a benign duplicate. The first
        // recorded supersession wins — state unchanged, zero effects, so the
        // shell mints no duplicate receipt for it.
        transition SupersedeAlreadySuperseded {
            on input Supersede { superseded_by_revision, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            update {}
            to Superseded
        }

        // --- Late delivery resolutions after supersession (0.7.2 D2a) ---
        //
        // Schedule delete (and revision-bumping update) revokes in-flight
        // claims by superseding the occurrence at commit time. The completion
        // waiter spawned for the dispatched delivery cannot be quiesced by
        // that commit — it legitimately resolves afterwards. These inputs are
        // therefore total in Superseded: each self-loops, leaves the recorded
        // supersession (phase, receipt authority, claim evidence,
        // superseded_by_revision) untouched, and records what the delivery
        // actually did as the typed late-arrival fact. "Not allowed" stays
        // meaningful everywhere else: the same inputs in Completed / Skipped /
        // Misfired / DeliveryFailed are still refused and classified
        // NotLiveForTerminal.

        transition LateCompleteAfterSupersession {
            on input Complete { at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            update {
                self.late_completion_recorded_at_utc_ms = Some(at_utc_ms);
                self.late_completion_resolution = Some(LateCompletionResolutionClass::DeliveryCompleted);
                self.late_completion_detail = None;
            }
            to Superseded
            emit LateCompletionResolutionRecorded {
                resolution: LateCompletionResolutionClass::DeliveryCompleted
            }
        }

        transition LateRuntimeCompletionCompletedAfterSupersession {
            on input ResolveRuntimeCompletion { outcome, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            guard "runtime_outcome_completed" { outcome == RuntimeCompletionOutcome::Completed }
            update {
                self.late_completion_recorded_at_utc_ms = Some(at_utc_ms);
                self.late_completion_resolution = Some(LateCompletionResolutionClass::RuntimeCompleted);
                self.late_completion_detail = detail;
            }
            to Superseded
            emit LateCompletionResolutionRecorded {
                resolution: LateCompletionResolutionClass::RuntimeCompleted
            }
        }

        transition LateRuntimeCompletionRejectedAfterSupersession {
            on input ResolveRuntimeCompletion { outcome, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            guard "runtime_outcome_rejected" {
                outcome == RuntimeCompletionOutcome::CallbackPending
                || outcome == RuntimeCompletionOutcome::Cancelled
                || outcome == RuntimeCompletionOutcome::Abandoned
            }
            update {
                self.late_completion_recorded_at_utc_ms = Some(at_utc_ms);
                self.late_completion_resolution = Some(LateCompletionResolutionClass::RuntimeRejected);
                self.late_completion_detail = detail;
            }
            to Superseded
            emit LateCompletionResolutionRecorded {
                resolution: LateCompletionResolutionClass::RuntimeRejected
            }
        }

        transition LateRuntimeCompletionTransportErrorAfterSupersession {
            on input ResolveRuntimeCompletion { outcome, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            guard "runtime_outcome_transport_error" { outcome == RuntimeCompletionOutcome::RuntimeTerminated }
            update {
                self.late_completion_recorded_at_utc_ms = Some(at_utc_ms);
                self.late_completion_resolution = Some(LateCompletionResolutionClass::RuntimeTransportError);
                self.late_completion_detail = detail;
            }
            to Superseded
            emit LateCompletionResolutionRecorded {
                resolution: LateCompletionResolutionClass::RuntimeTransportError
            }
        }

        transition LateRuntimeCompletionInternalErrorAfterSupersession {
            on input ResolveRuntimeCompletion { outcome, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            guard "runtime_outcome_internal_error" { outcome == RuntimeCompletionOutcome::FinalizationFailed }
            update {
                self.late_completion_recorded_at_utc_ms = Some(at_utc_ms);
                self.late_completion_resolution = Some(LateCompletionResolutionClass::RuntimeInternalError);
                self.late_completion_detail = detail;
            }
            to Superseded
            emit LateCompletionResolutionRecorded {
                resolution: LateCompletionResolutionClass::RuntimeInternalError
            }
        }

        transition LateDeliveryCompletionFailureAfterSupersession {
            on input ResolveDeliveryCompletionFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            update {
                self.late_completion_recorded_at_utc_ms = Some(at_utc_ms);
                self.late_completion_resolution = Some(LateCompletionResolutionClass::DeliveryCompletionFailed);
                self.late_completion_detail = detail;
            }
            to Superseded
            emit LateCompletionResolutionRecorded {
                resolution: LateCompletionResolutionClass::DeliveryCompletionFailed
            }
        }

        transition LateDeliveryFailureAfterSupersession {
            on input ResolveDeliveryFailure { reason, detail, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            update {
                self.late_completion_recorded_at_utc_ms = Some(at_utc_ms);
                self.late_completion_resolution = Some(LateCompletionResolutionClass::DeliveryFailed);
                self.late_completion_detail = detail;
            }
            to Superseded
            emit LateCompletionResolutionRecorded {
                resolution: LateCompletionResolutionClass::DeliveryFailed
            }
        }

        // --- Lease renewal (one per in-flight phase, self-loop) ---
        //
        // 2026-07 P0: a fixed lease with no renewal input in this machine's
        // vocabulary meant every delivery longer than the lease was reclaimed
        // mid-flight. Renewal is guarded on the presented claim token
        // matching the machine-owned token (idiom:
        // `self.claim_token == Some(claim_token)`) so only the live claim
        // holder can extend, and on monotonic extension so a stale renewal
        // can never shrink the lease. Renewal is deliberately NOT legal from
        // Claimed: nothing is in flight before DispatchStarted, so a Claimed
        // occurrence whose lease expires had a dead dispatcher and must be
        // reclaimed.

        transition RenewLeaseFromDispatching {
            on input RenewLease { claim_token, lease_expires_at_utc_ms, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Dispatching }
            guard "claim_token_matches" { self.claim_token == Some(claim_token) }
            guard "extension_is_monotonic" {
                self.lease_expires_at_utc_ms == None
                || self.lease_expires_at_utc_ms.get("value") <= lease_expires_at_utc_ms
            }
            update {
                self.lease_expires_at_utc_ms = Some(lease_expires_at_utc_ms);
            }
            to Dispatching
            emit LeaseRenewed
        }

        transition RenewLeaseFromAwaitingCompletion {
            on input RenewLease { claim_token, lease_expires_at_utc_ms, at_utc_ms }
            guard { self.lifecycle_phase == Phase::AwaitingCompletion }
            guard "claim_token_matches" { self.claim_token == Some(claim_token) }
            guard "extension_is_monotonic" {
                self.lease_expires_at_utc_ms == None
                || self.lease_expires_at_utc_ms.get("value") <= lease_expires_at_utc_ms
            }
            update {
                self.lease_expires_at_utc_ms = Some(lease_expires_at_utc_ms);
            }
            to AwaitingCompletion
            emit LeaseRenewed
        }

        // The first resident delivery must commit this selection under the
        // dispatch claim before calling the session. A legacy dispatch with
        // no binding has no proof that today's session is its original one.
        transition BindResidentSession {
            on input ResolveResidentSession { claim_token, session_id, existing_only, now_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Dispatching
                && self.claim_token == Some(claim_token)
                && self.lease_expires_at_utc_ms != None
                && now_utc_ms < self.lease_expires_at_utc_ms.get("value")
                && self.resident_session_id == None
                && self.resident_binding_open
                && existing_only == false
                && session_id != None
            }
            update {
                self.resident_session_id = session_id;
                self.resident_binding_open = false;
            }
            to Dispatching
            emit ResidentSessionResolved { session_id: session_id, observe_only: false }
        }

        // A replacement or an unavailable projection permits only a read
        // of the original session's admission. Never submit to a successor.
        transition ResolveBoundResidentSession {
            on input ResolveResidentSession { claim_token, session_id, existing_only, now_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Dispatching
                && self.claim_token == Some(claim_token)
                && self.lease_expires_at_utc_ms != None
                && now_utc_ms < self.lease_expires_at_utc_ms.get("value")
                && self.resident_session_id != None
            }
            to Dispatching
            emit ResidentSessionResolved {
                session_id: self.resident_session_id,
                observe_only: self.resident_session_id != session_id
            }
        }

        // A deferred dispatch may repeat only under its live claim through
        // the deadline millisecond. An unproven late claim gets one lookup
        // even if the clock subsequently moves back. Neither answer records
        // admission or spends another attempt. A refusal leaves recovery to
        // lease expiry and the existing receipt-based reclaim rules.
        transition DeferredRedriveAllowed {
            on input ClassifyDeferredRedrive { claim_token, redelivery, now_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Dispatching
                && self.claim_token == Some(claim_token)
                && self.lease_expires_at_utc_ms != None
                && now_utc_ms < self.lease_expires_at_utc_ms.get("value")
                && now_utc_ms <= self.misfire_deadline_utc_ms
                && redelivery != ClaimRedelivery::AfterUnprovenDispatch
                && self.busy_lookup_only == (redelivery == ClaimRedelivery::BusyLookup)
            }
            to Dispatching
            emit DeferredRedriveClassified { allowed: true }
        }

        transition DeferredRedriveStopped {
            on input ClassifyDeferredRedrive { claim_token, redelivery, now_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Dispatching
                && (
                    self.claim_token != Some(claim_token)
                    || self.lease_expires_at_utc_ms == None
                    || self.lease_expires_at_utc_ms.get("value") <= now_utc_ms
                    || self.misfire_deadline_utc_ms < now_utc_ms
                    || redelivery == ClaimRedelivery::AfterUnprovenDispatch
                    || self.busy_lookup_only != (redelivery == ClaimRedelivery::BusyLookup)
                )
            }
            to Dispatching
            emit DeferredRedriveClassified { allowed: false }
        }

        // --- Lease expired (one per source phase, returns to Pending) ---

        // On upgrade, releasing a first claim while still Claimed proves
        // there was no dispatch. All three releases from Claimed preserve
        // this fact before returning to Pending. A later claim can hide
        // an earlier dispatch even when the receipts have been evicted.
        transition LeaseExpiredFromClaimed {
            on input LeaseExpired { direct_mob_member, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Claimed }
            update {
                self.member_begin_permitted = self.member_begin_permitted
                    || (direct_mob_member && self.attempt_count == 1);
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
                self.claimed_at_utc_ms = None;
                self.dispatched_at_utc_ms = None;
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::LeaseExpired);
                self.receipt_failure_class = Some(OccurrenceFailureClass::LeaseLost);
                self.receipt_detail = Some("lease expired before completion");
            }
            to Pending
            emit LeaseExpired
        }

        transition LeaseExpiredFromDispatching {
            on input LeaseExpired { direct_mob_member, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Dispatching }
            update {
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
                self.claimed_at_utc_ms = None;
                self.dispatched_at_utc_ms = None;
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::LeaseExpired);
                self.receipt_failure_class = Some(OccurrenceFailureClass::LeaseLost);
                self.receipt_detail = Some("lease expired before completion");
            }
            to Pending
            emit LeaseExpired
        }

        transition LeaseExpiredFromAwaitingCompletion {
            on input LeaseExpired { direct_mob_member, at_utc_ms }
            guard { self.lifecycle_phase == Phase::AwaitingCompletion }
            update {
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
                self.claimed_at_utc_ms = None;
                self.dispatched_at_utc_ms = None;
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::LeaseExpired);
                self.receipt_failure_class = Some(OccurrenceFailureClass::LeaseLost);
                self.receipt_detail = Some("lease expired before completion");
            }
            to Pending
            emit LeaseExpired
        }

        transition ReleaseLeaseForPausedScheduleFromClaimed {
            on input ReleaseLeaseForPausedSchedule { direct_mob_member, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Claimed }
            update {
                self.member_begin_permitted = self.member_begin_permitted
                    || (direct_mob_member && self.attempt_count == 1);
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
                self.claimed_at_utc_ms = None;
                self.dispatched_at_utc_ms = None;
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::LeaseExpired);
                self.receipt_failure_class = Some(OccurrenceFailureClass::LeaseLost);
                self.receipt_detail = Some("lease released because schedule was paused before dispatch");
            }
            to Pending
            emit LeaseExpired
        }

        transition ReleaseLeaseForPausedScheduleFromDispatching {
            on input ReleaseLeaseForPausedSchedule { direct_mob_member, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Dispatching }
            update {
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
                self.claimed_at_utc_ms = None;
                self.dispatched_at_utc_ms = None;
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::LeaseExpired);
                self.receipt_failure_class = Some(OccurrenceFailureClass::LeaseLost);
                self.receipt_detail = Some("lease released because schedule was paused before dispatch");
            }
            to Pending
            emit LeaseExpired
        }

        transition ReleaseLeaseForPausedScheduleFromAwaitingCompletion {
            on input ReleaseLeaseForPausedSchedule { direct_mob_member, at_utc_ms }
            guard { self.lifecycle_phase == Phase::AwaitingCompletion }
            update {
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
                self.claimed_at_utc_ms = None;
                self.dispatched_at_utc_ms = None;
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::LeaseExpired);
                self.receipt_failure_class = Some(OccurrenceFailureClass::LeaseLost);
                self.receipt_detail = Some("lease released because schedule was paused before dispatch");
            }
            to Pending
            emit LeaseExpired
        }

        // 0.7.2 D2a: the driver's Frozen disposition (observed under a paused
        // schedule) can race a delete/update supersession that lands before
        // the lease release applies. Releasing the lease of an
        // already-superseded occurrence is a benign no-op — the supersession
        // already revoked the claim's meaning. State unchanged, zero effects,
        // so the shell mints no lease-expired receipt for it.
        transition ReleaseLeaseForPausedScheduleAfterSupersession {
            on input ReleaseLeaseForPausedSchedule { direct_mob_member, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            update {}
            to Superseded
        }

        // --- Claim given back before dispatch start ---
        //
        // The occurrence returns to Pending with its attempt count as it is;
        // the next claim counts the next attempt, as after an expiry. The
        // misfire deadline is not widened: ClaimPending still refuses a
        // Pending occurrence with no recorded dispatch past its deadline, and
        // ClassifyDue then requires its misfire. There is no arm from
        // Dispatching or AwaitingCompletion: once the dispatch start is
        // recorded the expiry and reclaim rules own the occurrence. For the
        // same reason a claim of an occurrence whose earlier attempt recorded
        // its dispatch (evidence Started or Accepted) is refused: its claim
        // stays and lapses with its lease, so the reclaim attempts past the
        // deadline are spent at lease pace. Inside the window every claim
        // counts an attempt, a claim that follows a release too.

        transition ReleaseClaimBeforeDispatchFromClaimed {
            on input ReleaseClaimBeforeDispatch { direct_mob_member, admission_evidence, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && admission_evidence == AdmissionEvidence::Unrecorded
            }
            update {
                self.member_begin_permitted = self.member_begin_permitted
                    || (direct_mob_member && self.attempt_count == 1);
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
                self.claimed_at_utc_ms = None;
                self.dispatched_at_utc_ms = None;
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::LeaseExpired);
                self.receipt_failure_class = Some(OccurrenceFailureClass::LeaseLost);
                self.receipt_detail = Some("claim released because dispatch could not start");
            }
            to Pending
            emit LeaseExpired
        }

        // A supersession that lands between the claim and the release already
        // revoked the claim: a benign no-op, as for the paused-schedule
        // release.
        transition ReleaseClaimBeforeDispatchAfterSupersession {
            on input ReleaseClaimBeforeDispatch { direct_mob_member, admission_evidence, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Superseded }
            update {}
            to Superseded
        }

        // --- Latest wins among overdue occurrences ---
        //
        // Only a never-claimed Pending occurrence: one that was claimed
        // before may have reached its target, and its outcome belongs to the
        // reclaim rules. The later occurrence must be due, so an occurrence
        // is never ended for one that cannot fire yet. No acknowledgement
        // goes to the schedule: its account is of revision supersessions.
        // There is no arm from any other phase: the store offers this only
        // for a Pending row inside its own scan, and a refusal fails that
        // row closed.
        transition SupersedeByLaterDueFromPending {
            on input SupersedeByLaterDue {
                later_occurrence_id,
                later_schedule_id,
                later_schedule_revision,
                later_due_at_utc_ms,
                at_utc_ms
            }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.overdue_latest_only == true
                && self.attempt_count == 0
                && later_occurrence_id != self.occurrence_id
                && later_schedule_id == self.schedule_id
                && later_schedule_revision == self.schedule_revision
                && later_due_at_utc_ms > self.due_at_utc_ms
                && later_due_at_utc_ms <= at_utc_ms
            }
            update {
                self.superseded_by_occurrence = Some(later_occurrence_id);
                self.superseded_by_revision = Some(self.schedule_revision);
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Superseded);
                self.receipt_failure_class = None;
                self.receipt_detail = None;
            }
            to Superseded
            emit Superseded
        }

        // --- What a plan stands for, and what a wake replaces (appended inputs) ---
        //
        // PlanOccurrence and Claim keep their released members. What the
        // planner and the claimer state beyond them arrives here, applied
        // by the same caller act beside the released input: after the
        // plan, and after the first claim. Neither says anything to the
        // outside.

        // Only an occurrence as its plan left it: Pending, never claimed,
        // with no choice and no count yet. The newest only is a choice
        // among the occurrences a catch-up window holds, and a count is
        // carried only under it.
        transition PlanStandsForFromPending {
            on input PlanStandsFor { overdue_latest_only, missed_due_times }
            guard {
                self.lifecycle_phase == Phase::Pending
                && self.attempt_count == 0
                && self.claimed_by == None
                && self.superseded_by_occurrence == None
                && self.overdue_latest_only == false
                && self.missed_due_times == None
                && (missed_due_times == None || overdue_latest_only == true)
                && missed_due_times != Some(0)
                && (overdue_latest_only == false
                    || self.misfire_policy == MisfirePolicy::CatchUpWithin)
            }
            update {
                self.overdue_latest_only = overdue_latest_only;
                self.missed_due_times = missed_due_times;
            }
            to Pending
        }

        // The count of what the wake replaces belongs to the first claim:
        // it is admitted only on an occurrence that is Claimed for the
        // first time and whose dispatch has not started, planned under
        // latest only, never zero, and never below what the occurrence
        // already stands for. A Pending occurrence refuses it, so no
        // count exists without its claim; a reclaim refuses it, so the
        // number is never restated; and once the dispatch has started
        // the wake's facts are fixed.
        transition RecordReplacedDueTimesFromClaimed {
            on input RecordReplacedDueTimes { replaced_due_times }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && self.attempt_count == 1
                && self.delivery_correlation_id == None
                && self.dispatched_at_utc_ms == None
                && self.receipt_stage == None
                && self.overdue_latest_only == true
                && replaced_due_times > 0
                && (self.missed_due_times == None
                    || self.missed_due_times.get("value") <= replaced_due_times)
            }
            update {
                self.missed_due_times = Some(replaced_due_times);
            }
            to Claimed
        }
        // A refused count has no refusal class of its own: the released
        // claim refusal classes keep their released guards, and a class
        // for it would be one more transition for each phase. The claim
        // it came with is refused with it, and the caller is answered
        // that the refusal has no class.

        // The condition's verdict belongs to a claimed occurrence whose
        // dispatch has not started: a Pending occurrence, one that is being
        // dispatched and an ended one refuse it, so a verdict can neither
        // end an occurrence that is in flight nor one nobody claimed. A
        // condition that is met changes nothing: the occurrence stays
        // claimed and its claimer goes on to the dispatch.
        transition ConditionMetFromClaimed {
            on input ResolveCondition { met, detail, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && self.delivery_correlation_id == None
                && self.dispatched_at_utc_ms == None
                && self.receipt_stage == None
            }
            guard "met" { met == true }
            to Claimed
        }

        // A condition that is not met ends the occurrence Skipped, with a
        // skip receipt and no failure class: nothing failed. It never
        // fires, and `condition_not_met` says why it was skipped.
        transition ConditionNotMetSkipsFromClaimed {
            on input ResolveCondition { met, detail, at_utc_ms }
            guard {
                self.lifecycle_phase == Phase::Claimed
                && self.delivery_correlation_id == None
                && self.dispatched_at_utc_ms == None
                && self.receipt_stage == None
            }
            guard "not_met" { met == false }
            update {
                self.condition_not_met = true;
                self.failure_detail = detail;
                self.completed_at_utc_ms = Some(at_utc_ms);
                self.receipt_recorded_at_utc_ms = Some(at_utc_ms);
                self.receipt_stage = Some(DeliveryReceiptStage::Skipped);
                self.receipt_failure_class = None;
                self.receipt_detail = detail;
                self.claimed_by = None;
                self.lease_expires_at_utc_ms = None;
                self.claim_token = None;
                self.delivery_correlation_id = None;
            }
            to Skipped
            emit Skipped
        }
    }
}

impl OccurrenceLifecycleState {
    /// A phase-only projection of the generated predicate used by
    /// live_claim_requires_owner. It needs no recovery or synthetic row.
    pub fn is_live_claim_phase(self) -> bool {
        OccurrenceLifecycleMachineAuthority::is_live_claim_phase(&self)
    }
}

// Stub types for compilation — in the real port these would come from meerkat-schedule
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OccurrenceId(pub String);

/// Typed trigger identity an occurrence was planned from. String-backed
/// newtype so the machine cannot confuse it with policy keys or binding ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerKey(pub String);
impl<T: Into<String>> From<T> for TriggerKey {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Typed target-binding identity that determines delivery target resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetBindingId(pub String);
impl<T: Into<String>> From<T> for TargetBindingId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Typed claim-owner identity that determines lease ownership.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimOwner(pub String);
impl<T: Into<String>> From<T> for ClaimOwner {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Typed delivery correlation identity that ties receipts to dispatches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorrelationId(pub String);
impl<T: Into<String>> From<T> for CorrelationId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}
impl<T: Into<String>> From<T> for OccurrenceId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleId(pub String);
impl<T: Into<String>> From<T> for ScheduleId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimToken(pub String);
impl<T: Into<String>> From<T> for ClaimToken {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionId(pub String);
impl<T: Into<String>> From<T> for SessionId {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

/// Typed runtime-outcome receipt key (UUID-backed at the shell seam). Ties an
/// occurrence's recorded receipt to the runtime completion outcome it
/// projects; never a raw `String` the machine could confuse with detail text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeOutcomeKey(pub String);
impl<T: Into<String>> From<T> for RuntimeOutcomeKey {
    fn from(s: T) -> Self {
        Self(s.into())
    }
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OccurrenceFailureClass {
    TargetMaterializationFailed,
    TargetMissing,
    TargetBusy,
    RuntimeRejected,
    MobRejected,
    LeaseLost,
    TransportError,
    InternalError,
    ScheduleMandateUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeCompletionOutcome {
    Completed,
    CallbackPending,
    Cancelled,
    Abandoned,
    FinalizationFailed,
    RuntimeTerminated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryAdmissionOutcome {
    Accepted,
    Deduplicated,
}

/// What an occurrence's receipt history proves about its earlier attempts'
/// target admission. The store derives it per row; no state field carries
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmissionEvidence {
    /// Neither a DispatchStarted nor a DispatchAccepted receipt.
    Unrecorded,
    /// A DispatchStarted receipt and no DispatchAccepted one: the dispatch
    /// started, and its admission was never proven.
    Started,
    /// A DispatchAccepted receipt: the target admitted the delivery.
    Accepted,
}

/// The attempts an occurrence with recorded dispatch evidence may use past
/// its misfire deadline. The guards above spell it as the literal 5; a test
/// pins the two equal.
pub const ADMITTED_RECLAIM_ATTEMPT_CAP: u64 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryCompletionFailureReason {
    CompletionFutureFailed,
    RuntimeCompletionChannelClosed,
    RuntimeCompletionAuthorityUnavailable,
    RuntimeCompletionHandleMissing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryFailureReason {
    TargetMaterializationFailed,
    TargetMissing,
    TargetBusy,
    RuntimeRejected,
    MobRejected,
    TransportError,
    InternalError,
    ScheduleMandateUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OccurrenceTargetProbeOutcome {
    Ready,
    Busy,
    Missing,
}

/// The redelivery a claim named in its effects, reported with that claim's
/// target probe. No state field carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimRedelivery {
    /// No redelivery: a first claim, or a reclaim that delivers as before.
    Ordinary,
    /// The claim emitted ReclaimedAfterAdmission.
    AfterAdmission,
    /// The claim emitted ReclaimedAfterUnprovenDispatch.
    AfterUnprovenDispatch,
    /// The busy probe requires an existing-only lookup inside the window.
    BusyLookup,
}

/// Pure observation of the owning schedule's lifecycle phase, extracted by the
/// driver shell and fed to the occurrence authority during claimed-occurrence
/// pre-dispatch reconciliation. Mirrors the schedule-domain `SchedulePhase`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimedDispatchSchedulePhase {
    Active,
    Paused,
    Deleted,
}

/// Machine-owned disposition verdict for a claimed occurrence awaiting
/// dispatch. The driver shell mirrors this rather than deciding it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimedDispatchDisposition {
    /// Schedule is paused: release the lease and leave the occurrence pending.
    Frozen,
    /// Schedule was deleted or the claim is for a stale revision: terminalize
    /// the occurrence as superseded by `superseded_by_revision`.
    Supersede,
    /// Schedule is active and the claimed revision is current: dispatch.
    Ready,
    /// The claimed revision is ahead of the schedule's current revision — an
    /// impossible/corrupt fact the driver surfaces as an internal error.
    FutureRevision,
}

/// Machine-owned disposition verdict for a dispatched occurrence whose delivery
/// has completed. The driver shell mirrors this rather than deciding it. Unlike
/// the pre-dispatch disposition, a paused schedule does not supersede an
/// already-completed delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionSupersessionDisposition {
    /// Schedule was deleted or the claim is for a revision behind the
    /// schedule's current revision: terminalize the completed occurrence as
    /// superseded by `superseded_by_revision`.
    Supersede,
    /// Terminalize the completed occurrence on its delivery result.
    Proceed,
    /// The occurrence is already Superseded (the schedule-commit supersession
    /// sweep landed between dispatch and completion). The driver delivers the
    /// completion outcome as a typed late-arrival record; no fresh terminal
    /// transition or receipt is minted.
    AlreadySuperseded,
}

/// Typed class of a delivery resolution that arrived after the occurrence
/// was superseded (0.7.2 D2a). Mirrors the outcome classes the live terminal
/// transitions distinguish, so a superseded occurrence still records what its
/// dispatched delivery actually did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LateCompletionResolutionClass {
    /// `Complete` — the delivery finished successfully.
    DeliveryCompleted,
    /// `ResolveRuntimeCompletion` with `Completed`.
    RuntimeCompleted,
    /// `ResolveRuntimeCompletion` with `CallbackPending`/`Cancelled`/`Abandoned`.
    RuntimeRejected,
    /// `ResolveRuntimeCompletion` with `RuntimeTerminated`.
    RuntimeTransportError,
    /// `ResolveRuntimeCompletion` with `FinalizationFailed`.
    RuntimeInternalError,
    /// `ResolveDeliveryCompletionFailure` — the completion future failed.
    DeliveryCompletionFailed,
    /// `ResolveDeliveryFailure` — the delivery adapter reported failure.
    DeliveryFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryReceiptStage {
    Planned,
    Claimed,
    DispatchStarted,
    DispatchAccepted,
    AwaitingCompletion,
    Completed,
    Skipped,
    Misfired,
    Superseded,
    DeliveryFailed,
    LeaseExpired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OccurrenceTransitionFailureRefusalKind {
    NoMatchingTransition,
    GuardRejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OccurrenceTransitionFailureClassKind {
    PlanRejected,
    TargetSyncRejected,
    ReceiptRecordRejected,
    DueClassificationRejected,
    ClaimedDispatchClassificationRejected,
    CompletionSupersessionClassificationRejected,
    ClaimRejected,
    NotPendingForClaim,
    /// The class of a refused `DispatchStarted` or `ReleaseClaimBeforeDispatch`:
    /// it is keyed by the input, so it is imprecise for a release refused on
    /// an occurrence that is claimed but whose earlier attempt recorded its
    /// dispatch.
    NotClaimed,
    NotDispatching,
    NotLeaseHolding,
    NotLiveForTerminal,
    /// `ClassifyStaleCompletionArrival` was refused (its trigger was not a
    /// completion-shaped input variant).
    StaleCompletionArrivalClassificationRejected,
}
