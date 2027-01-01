# schedule_runtime_bundle

_Generated from the Rust composition catalog. Do not edit by hand._

## Machines
- `occurrence`: `OccurrenceLifecycleMachine` @ actor `occurrence_authority`
- `schedule`: `ScheduleLifecycleMachine` @ actor `schedule_authority`

## Routes
- `revision_supersede_enters_occurrence_authority`: `schedule`.`SupersedePendingOccurrences` -> `occurrence`.`Supersede` [Immediate]
- `occurrence_supersede_ack_returns_to_schedule`: `occurrence`.`OccurrencesSuperseded` -> `schedule`.`ConfirmOccurrencesSuperseded` [Immediate]

## Target Selectors
- `(none)`

## Driver
- `(none)`

## Transaction Plans
- `transactional_runtime_claim` via `claim_and_runtime_handoff` / `ScheduleStore::claim_due_occurrences` — transactional claim establishes the durable lease before runtime delivery begins

## Scheduler Rules
- `(none)`

## Structural Requirements
- `(none)`

## Behavioral Invariants
- `(none)`

## Coverage
### Code Anchors
- `schedule_revision_commit` (route `revision_supersede_enters_occurrence_authority`): `crates/meerkat-schedule/src/store.rs` — PendingSupersession carries the revision and store time from the schedule to the occurrence
- `schedule_supersession_feedback` (route `occurrence_supersede_ack_returns_to_schedule`): `crates/meerkat-schedule/src/store.rs` — apply_supersession_feedback returns the occurrence acknowledgement to the schedule
- `schedule_runtime_bundle_schema` (route `revision_supersede_enters_occurrence_authority`): `crates/meerkat-machine-schema/src/catalog/compositions.rs` — formal schedule runtime bundle composition

### Scenarios
- `runtime-supersession-ack` — the occurrence returns its identity and superseding revision to the schedule
- `runtime-revision-supersede` — the schedule sends a revision change to the occurrence for a runtime target
