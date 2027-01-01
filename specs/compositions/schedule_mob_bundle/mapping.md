

<!-- GENERATED_COVERAGE_START -->
## Generated Coverage
This section is generated from the Rust composition catalog. Do not edit it by hand.

### Composition
- `schedule_mob_bundle`

### Code Anchors
- `schedule_revision_commit` (route `revision_supersede_enters_occurrence_authority`): `crates/meerkat-schedule/src/store.rs` — PendingSupersession carries the revision and store time from the schedule to the occurrence
- `schedule_supersession_feedback` (route `occurrence_supersede_ack_returns_to_schedule`): `crates/meerkat-schedule/src/store.rs` — apply_supersession_feedback returns the occurrence acknowledgement to the schedule
- `schedule_mob_bundle_schema` (route `revision_supersede_enters_occurrence_authority`): `crates/meerkat-machine-schema/src/catalog/compositions.rs` — formal schedule mob bundle composition

### Scenarios
- `mob-supersession-ack` — the occurrence returns its identity and superseding revision to the schedule
- `mob-revision-supersede` — the schedule sends a revision change to the occurrence for a mob target

### Routes
- `revision_supersede_enters_occurrence_authority`
  - anchors: (unclaimed)
  - scenarios: `mob-revision-supersede`
- `occurrence_supersede_ack_returns_to_schedule`
  - anchors: (unclaimed)
  - scenarios: `mob-supersession-ack`

### Scheduler Rules
- `(none)`

### Invariants
- `(none)`


<!-- GENERATED_COVERAGE_END -->
