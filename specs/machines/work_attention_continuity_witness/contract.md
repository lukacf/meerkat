# WorkAttentionContinuityWitnessMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::work_attention_continuity_witness`

## State
- Phase enum: `Absent | Seated | Unseated`
- `store_identity`: `Option<AttentionLedgerIdentity>`
- `epoch`: `u64`
- `starts`: `u64`
- `resolutions`: `u64`
- `resolutions_intended`: `u64`
- `pending_start`: `Option<AttentionAttemptBinding>`
- `pending_start_count`: `u64`

## Inputs
- `Enroll`(store_identity: Option<AttentionLedgerIdentity>)
- `Reseat`(store_identity: Option<AttentionLedgerIdentity>, epoch: u64, starts: u64, resolutions: u64)
- `SettleStart`(ledger_identity: Option<AttentionLedgerIdentity>, ledger_epoch: u64, ledger_starts: u64, row_known: Bool, row_starts: u64)
- `Observe`(ledger_identity: Option<AttentionLedgerIdentity>, ledger_epoch: u64, ledger_starts: u64, ledger_resolutions: u64)
- `Describe`(ledger_identity: Option<AttentionLedgerIdentity>)
- `IntendStart`(binding: AttentionAttemptBinding, attempt_count: u64, ledger_starts_after: u64)
- `StartCommitted`(binding: AttentionAttemptBinding, attempt_count: u64, ledger_starts_after: u64)
- `StartNotCommitted`(binding: AttentionAttemptBinding, attempt_count: u64)
- `IntendResolution`(ledger_resolutions_after: u64)
- `ResolutionCommitted`(ledger_resolutions_after: u64)
- `ResolutionNotCommitted`(ledger_resolutions_after: u64)

## Signals

## Effects
- `Enrolled`
- `Reseated`
- `StartSettled`(settlement: AttentionWitnessStartSettlement)
- `WitnessObserved`(condition: AttentionWitnessCondition)
- `StartAnnounced`
- `StartRefusedAsPutBack`
- `StartCounted`
- `StartAlreadyCounted`
- `StartWithdrawn`
- `StartNothingToWithdraw`
- `ResolutionAnnounced`
- `ResolutionRefusedAsPutBack`
- `ResolutionCounted`
- `ResolutionAlreadyCounted`
- `ResolutionRefusedAsNeverAnnounced`
- `ResolutionWithdrawn`
- `ResolutionNothingToWithdraw`
- `ResolutionPassedBy`

## Helpers
- `witness_at_zero`(epoch: u64, starts: u64, resolutions_intended: u64, pending_start_count: u64) -> `Bool`
- `pending_start_is_recorded`(row_known: Bool, row_starts: u64, pending_start_count: u64, starts: u64, ledger_starts: u64) -> `Bool`
- `pending_start_is_not_recorded`(row_known: Bool, row_starts: u64, pending_start_count: u64, starts: u64, ledger_starts: u64) -> `Bool`

## Invariants
- `absent_holds_nothing`
- `written_witness_names_a_ledger`
- `announced_resolutions_cover_the_counted`
- `pending_start_names_a_start`

## Transitions
### `EnrollNew`
- From: `Absent`
- On: `Enroll`(store_identity)
- Guards:
  - `names_a_store`
- Emits: `Enrolled`
- To: `Seated`

### `EnrollOverACutCreation`
- From: `Seated`
- On: `Enroll`(store_identity)
- Guards:
  - `names_a_store`
  - `nothing_ever_happened_under_it`
- Emits: `Enrolled`
- To: `Seated`

### `ReseatWhereNoWitnessWas`
- From: `Absent`
- On: `Reseat`(store_identity, epoch, starts, resolutions)
- Guards:
  - `names_a_store`
- Emits: `Reseated`
- To: `Seated`

### `ReseatASeatedWitness`
- From: `Seated`
- On: `Reseat`(store_identity, epoch, starts, resolutions)
- Guards:
  - `names_a_store`
- Emits: `Reseated`
- To: `Seated`

### `ReseatAnUnseatedWitness`
- From: `Unseated`
- On: `Reseat`(store_identity, epoch, starts, resolutions)
- Guards:
  - `names_a_store`
- Emits: `Reseated`
- To: `Seated`

### `SettleStartRolledForward`
- From: `Seated`
- On: `SettleStart`(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
- Guards:
  - `this_ledger`
  - `this_epoch`
  - `a_start_is_pending`
  - `the_ledger_holds_its_record`
- Emits: `StartSettled`
- To: `Seated`

### `SettleStartRolledBack`
- From: `Seated`
- On: `SettleStart`(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
- Guards:
  - `this_ledger`
  - `this_epoch`
  - `a_start_is_pending`
  - `the_ledger_does_not_hold_its_record_one_ahead`
  - `the_ledger_holds_no_record_and_counts_level`
- Emits: `StartSettled`
- To: `Seated`

### `SettleStartLeft`
- From: `Seated`
- On: `SettleStart`(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
- Guards:
  - `this_ledger`
  - `this_epoch`
  - `a_start_is_pending`
  - `the_ledger_does_not_hold_its_record_one_ahead`
  - `nor_is_it_level_without_the_record`
- Emits: `StartSettled`
- To: `Seated`

### `SettleStartNothingPending`
- From: `Seated`
- On: `SettleStart`(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
- Guards:
  - `this_ledger`
  - `this_epoch`
  - `no_start_is_pending`
- Emits: `StartSettled`
- To: `Seated`

### `SettleStartAnotherEpoch`
- From: `Seated`
- On: `SettleStart`(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
- Guards:
  - `this_ledger`
  - `another_epoch`
- Emits: `StartSettled`
- To: `Seated`

### `SettleStartAnotherLedger`
- From: `Seated`
- On: `SettleStart`(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
- Guards:
  - `another_ledger`
- Emits: `StartSettled`
- To: `Seated`

### `SettleStartNotSeatedAbsent`
- From: `Absent`
- On: `SettleStart`(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
- Emits: `StartSettled`
- To: `Absent`

### `SettleStartNotSeatedUnseated`
- From: `Unseated`
- On: `SettleStart`(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
- Emits: `StartSettled`
- To: `Unseated`

### `ObserveCountsTheLedger`
- From: `Seated`
- On: `Observe`(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
- Guards:
  - `this_ledger`
  - `this_epoch`
  - `the_ledger_holds_exactly_what_was_announced`
  - `the_ledger_holds_exactly_the_counted_starts`
  - `no_start_is_left_pending`
- Emits: `WitnessObserved`
- To: `Seated`

### `ObserveUnseatsOnAStartLeftPending`
- From: `Seated`
- On: `Observe`(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
- Guards:
  - `this_ledger`
  - `this_epoch`
  - `the_ledger_holds_exactly_what_was_announced`
  - `the_ledger_holds_exactly_the_counted_starts`
  - `a_start_is_left_pending`
- Emits: `WitnessObserved`
- To: `Unseated`

### `ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks`
- From: `Seated`
- On: `Observe`(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
- Guards:
  - `this_ledger`
  - `this_epoch`
  - `the_ledger_lacks_an_announced_resolution`
- Emits: `WitnessObserved`
- To: `Unseated`

### `ObserveUnseatsOnAResolutionNeverAnnounced`
- From: `Seated`
- On: `Observe`(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
- Guards:
  - `this_ledger`
  - `this_epoch`
  - `the_ledger_counts_a_resolution_never_announced`
- Emits: `WitnessObserved`
- To: `Unseated`

### `ObserveUnseatsOnStartsTheLedgerLacks`
- From: `Seated`
- On: `Observe`(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
- Guards:
  - `this_ledger`
  - `this_epoch`
  - `the_ledger_holds_exactly_what_was_announced`
  - `the_ledger_lacks_counted_starts`
- Emits: `WitnessObserved`
- To: `Unseated`

### `ObserveUnseatsOnAStartNeverCounted`
- From: `Seated`
- On: `Observe`(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
- Guards:
  - `this_ledger`
  - `this_epoch`
  - `the_ledger_holds_exactly_what_was_announced`
  - `the_ledger_counts_a_start_never_counted`
- Emits: `WitnessObserved`
- To: `Unseated`

### `ObserveAnotherEpoch`
- From: `Seated`
- On: `Observe`(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
- Guards:
  - `this_ledger`
  - `another_epoch`
- Emits: `WitnessObserved`
- To: `Seated`

### `ObserveAnotherLedger`
- From: `Seated`
- On: `Observe`(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
- Guards:
  - `another_ledger`
- Emits: `WitnessObserved`
- To: `Seated`

### `ObserveUnseated`
- From: `Unseated`
- On: `Observe`(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
- Emits: `WitnessObserved`
- To: `Unseated`

### `ObserveAbsent`
- From: `Absent`
- On: `Observe`(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
- Emits: `WitnessObserved`
- To: `Absent`

### `DescribeNames`
- From: `Seated`
- On: `Describe`(ledger_identity)
- Guards:
  - `this_ledger`
  - `no_announcement_is_outstanding`
- Emits: `WitnessObserved`
- To: `Seated`

### `DescribeAnAnnouncementOutstanding`
- From: `Seated`
- On: `Describe`(ledger_identity)
- Guards:
  - `this_ledger`
  - `an_announcement_is_outstanding`
- Emits: `WitnessObserved`
- To: `Seated`

### `DescribeAnotherLedgerSeated`
- From: `Seated`
- On: `Describe`(ledger_identity)
- Guards:
  - `another_ledger`
- Emits: `WitnessObserved`
- To: `Seated`

### `DescribeAnotherLedgerUnseated`
- From: `Unseated`
- On: `Describe`(ledger_identity)
- Guards:
  - `another_ledger`
- Emits: `WitnessObserved`
- To: `Unseated`

### `DescribeUnseated`
- From: `Unseated`
- On: `Describe`(ledger_identity)
- Guards:
  - `this_ledger`
- Emits: `WitnessObserved`
- To: `Unseated`

### `DescribeAbsent`
- From: `Absent`
- On: `Describe`(ledger_identity)
- Emits: `WitnessObserved`
- To: `Absent`

### `IntendStartAnnounced`
- From: `Seated`
- On: `IntendStart`(binding, attempt_count, ledger_starts_after)
- Guards:
  - `above_the_counted_starts`
  - `no_start_is_pending`
  - `names_a_start`
  - `is_the_next_start`
- Emits: `StartAnnounced`
- To: `Seated`

### `IntendStartPutBack`
- From: `Seated`
- On: `IntendStart`(binding, attempt_count, ledger_starts_after)
- Guards:
  - `at_or_below_the_counted_starts`
- Emits: `StartRefusedAsPutBack`
- To: `Unseated`

### `StartCommittedCounted`
- From: `Seated`
- On: `StartCommitted`(binding, attempt_count, ledger_starts_after)
- Guards:
  - `is_the_pending_start`
  - `at_its_count`
  - `is_the_next_start`
- Emits: `StartCounted`
- To: `Seated`

### `StartCommittedAlreadyCounted`
- From: `Seated`
- On: `StartCommitted`(binding, attempt_count, ledger_starts_after)
- Guards:
  - `is_not_the_pending_start`
  - `the_witness_counts_it`
- Emits: `StartAlreadyCounted`
- To: `Seated`

### `StartNotCommittedWithdrawn`
- From: `Seated`
- On: `StartNotCommitted`(binding, attempt_count)
- Guards:
  - `is_the_pending_start`
  - `at_its_count`
- Emits: `StartWithdrawn`
- To: `Seated`

### `StartNotCommittedNothingToWithdraw`
- From: `Seated`
- On: `StartNotCommitted`(binding, attempt_count)
- Guards:
  - `is_not_the_pending_start`
- Emits: `StartNothingToWithdraw`
- To: `Seated`

### `IntendResolutionAnnounced`
- From: `Seated`
- On: `IntendResolution`(ledger_resolutions_after)
- Guards:
  - `above_what_is_announced`
- Emits: `ResolutionAnnounced`
- To: `Seated`

### `IntendResolutionPutBack`
- From: `Seated`
- On: `IntendResolution`(ledger_resolutions_after)
- Guards:
  - `at_or_below_what_is_announced`
- Emits: `ResolutionRefusedAsPutBack`
- To: `Unseated`

### `IntendResolutionPassedByAbsent`
- From: `Absent`
- On: `IntendResolution`(ledger_resolutions_after)
- Emits: `ResolutionPassedBy`
- To: `Absent`

### `IntendResolutionPassedByUnseated`
- From: `Unseated`
- On: `IntendResolution`(ledger_resolutions_after)
- Emits: `ResolutionPassedBy`
- To: `Unseated`

### `ResolutionCommittedCounted`
- From: `Seated`
- On: `ResolutionCommitted`(ledger_resolutions_after)
- Guards:
  - `above_the_counted`
  - `within_what_was_announced`
- Emits: `ResolutionCounted`
- To: `Seated`

### `ResolutionCommittedRefusedAsNeverAnnounced`
- From: `Seated`
- On: `ResolutionCommitted`(ledger_resolutions_after)
- Guards:
  - `above_the_counted`
  - `beyond_what_was_announced`
- Emits: `ResolutionRefusedAsNeverAnnounced`
- To: `Unseated`

### `ResolutionCommittedAlreadyCounted`
- From: `Seated`
- On: `ResolutionCommitted`(ledger_resolutions_after)
- Guards:
  - `at_or_below_the_counted`
- Emits: `ResolutionAlreadyCounted`
- To: `Seated`

### `ResolutionCommittedPassedByAbsent`
- From: `Absent`
- On: `ResolutionCommitted`(ledger_resolutions_after)
- Emits: `ResolutionPassedBy`
- To: `Absent`

### `ResolutionCommittedPassedByUnseated`
- From: `Unseated`
- On: `ResolutionCommitted`(ledger_resolutions_after)
- Emits: `ResolutionPassedBy`
- To: `Unseated`

### `ResolutionNotCommittedWithdrawn`
- From: `Seated`
- On: `ResolutionNotCommitted`(ledger_resolutions_after)
- Guards:
  - `is_the_newest_announcement`
  - `is_not_counted`
- Emits: `ResolutionWithdrawn`
- To: `Seated`

### `ResolutionNotCommittedNothingToWithdraw`
- From: `Seated`
- On: `ResolutionNotCommitted`(ledger_resolutions_after)
- Guards:
  - `is_not_the_newest_announcement_or_is_counted`
- Emits: `ResolutionNothingToWithdraw`
- To: `Seated`

### `ResolutionNotCommittedPassedByAbsent`
- From: `Absent`
- On: `ResolutionNotCommitted`(ledger_resolutions_after)
- Emits: `ResolutionPassedBy`
- To: `Absent`

### `ResolutionNotCommittedPassedByUnseated`
- From: `Unseated`
- On: `ResolutionNotCommitted`(ledger_resolutions_after)
- Emits: `ResolutionPassedBy`
- To: `Unseated`

## Coverage
### Code Anchors
- `work_attention_continuity_witness` (machine `WorkAttentionContinuityWitnessMachine`): `crates/meerkat-workgraph/src/store/attention_weighing/witness.rs` — WorkAttentionContinuityWitnessMachine owns the whole life of the host's continuity witness of one attention weighing ledger: how it is enrolled by the ledger's creation and seated again by a declared restore, what a reading settles (a pending start rolled forward, rolled back or left; the ledger's resolutions counted), what the brackets of a start and of a resolution change, and when the witness unseats itself for good (the ledger behind it, a ledger that counts a resolution it never heard announced or a start it never counted, an announcement it already holds, or the commit of a resolution that was never announced); the file witness persists exactly this state and mirrors each answer. Two things stay with that shell because the machine cannot own them: a file that is torn, unreadable or of an unknown version holds no state to recover, so nothing can be asked of the machine about it (the shell answers that such a witness names nothing, and nothing but the declared restore writes over it); and the mechanics of keeping a state (the write by rename with its syncs and its read back, the one-holder lock, the check that the witness directory is outside the restored root), which are how a state is kept and not what it becomes. A per-record protocol (each resolution's announcement naming its record, with evidence of the witness's own that every other record's continuity is unaffected) is a possible later design and is not here: a kill between a resolution's announcement and the ledger's commit closes the whole ledger, because in that window nothing may be relied on for any record

### Scenarios
- `work_attention_continuity_witness_life` — a witness is enrolled by the creation, announces and counts a start and a resolution, settles what a kill interrupted at the next reading, unseats itself when the ledger reads behind it, counts or commits a resolution that was never announced, or announces what it already holds, passes a resolution by once it names nothing, and is seated again only by a declared restore
