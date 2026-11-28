# WorkAttentionLifecycleMachine Mapping Note

<!-- GENERATED_COVERAGE_START -->
## Generated Coverage
This section is generated from the Rust machine catalog. Do not edit it by hand.

### Machine
- `WorkAttentionLifecycleMachine`

### Code Anchors
- `work_attention_lifecycle` (machine `WorkAttentionLifecycleMachine`): `crates/meerkat-workgraph/src/machine.rs` — WorkAttentionMachine domain-facing lifecycle transition seam over Pause, Resume, Stop, and Supersede; effects AttentionPaused, AttentionResumed, AttentionStopped, AttentionSuperseded; invariants live_has_no_terminal_time, paused_has_pause_state, superseded_records_successor; Paused may have no deadline; revision, timed pause eligibility, stopped state, and supersession target ownership
- `work_attention_weighing` (machine `WorkAttentionLifecycleMachine`): `crates/meerkat-workgraph/src/store/attention_weighing.rs` — crate-private seam that hands the machine a binding's weighing record, the item's revision and the store's claim observation, and mirrors the verdict, the unweighed mark, the claim binding, the committed turn start and the turn completion; memory store only, with no caller yet

### Scenarios
- `work_attention_pause_resume_stop` — PauseActive, PausePaused, ResumePaused, SupersedeActive, SupersedePaused, StopActive, StopPaused, AttentionPaused, AttentionResumed, AttentionSuperseded, AttentionStopped, live_has_no_terminal_time, paused_has_pause_state, superseded_records_successor, timed pause eligibility, CAS revision, and terminal work item attention stop stay under WorkAttentionLifecycleMachine authority
- `work_attention_turn_start_decision` — whether an owed attention turn may start stays under WorkAttentionLifecycleMachine authority: exactly one weighing verdict per observation, a start only while the record's claim stands, once per offered count and only from Active, and a completion only for the revision its turn was started at

### Transitions
- `PauseActive`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `PausePaused`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `ResumePaused`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `SupersedeActive`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `SupersedePaused`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `StopActive`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `StopPaused`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `ClassifyEligibilityActive`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ClassifyEligibilityPausedElapsed`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ClassifyEligibilityPausedPending`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ClassifyEligibilitySuperseded`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ClassifyEligibilityStopped`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ClassifyAuthorityActive`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ClassifyAuthorityPaused`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ClassifyAuthoritySuperseded`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ClassifyAuthorityStopped`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `ClassifyWeighingNoRecord`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `ClassifyWeighingClaimLost`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `ClassifyWeighingClaimChanged`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `ClassifyWeighingNeverWeighed`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `ClassifyWeighingStartedBehind`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `ClassifyWeighingStartedCurrent`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `ClassifyWeighingBehind`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `ClassifyWeighingCurrent`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `ClassifyWeighingNotActivePaused`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `ClassifyWeighingNotActiveSuperseded`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `ClassifyWeighingNotActiveStopped`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `MarkUnweighedClaimed`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `MarkUnweighedUnclaimed`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `BindClaimActive`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `TurnStartFirst`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `TurnCompletedActive`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`

### Effects
- `AttentionPaused`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `AttentionResumed`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `AttentionSuperseded`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `AttentionStopped`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `AttentionEligibilityClassified`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `AttentionAuthorityClassified`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `AttentionWeighingClassified`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `AttentionWeighingRecorded`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `AttentionClaimBound`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`

### Invariants
- `live_has_no_terminal_time`
  - anchors: (unclaimed)
  - scenarios: `work_attention_pause_resume_stop`
- `paused_has_pause_state`
  - anchors: `work_attention_lifecycle`
  - scenarios: `work_attention_pause_resume_stop`
- `superseded_records_successor`
  - anchors: (unclaimed)
  - scenarios: `work_attention_pause_resume_stop`
- `unrecorded_carries_no_revision`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`
- `unrecorded_is_unbound`
  - anchors: `work_attention_weighing`
  - scenarios: `work_attention_turn_start_decision`


<!-- GENERATED_COVERAGE_END -->
