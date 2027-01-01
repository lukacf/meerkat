# WorkDeclaredRowsLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::work_declared_rows_lifecycle`

## State
- Phase enum: `Closed | NotRead | Reading | Read | NotReadable | Writing | Unresolved`
- `keeps_document`: `Bool`
- `row_limit`: `u64`
- `speaking`: `WorkDeclaredSpeaking`
- `read_malformed`: `Bool`
- `revision`: `u64`
- `highest_revision`: `u64`
- `row_slot`: `Map<String, String>`
- `row_kind`: `Map<String, WorkDeclaredRowKind>`
- `row_mob`: `Map<String, String>`
- `row_incarnation`: `Map<String, String>`
- `row_authority`: `Map<String, String>`
- `row_generation`: `Map<String, u64>`
- `declared_set`: `Set<String>`
- `grant_rows`: `Set<String>`
- `succession_rows`: `Set<String>`
- `slot_row`: `Map<String, String>`
- `used_rows`: `Set<String>`
- `staged_revision`: `u64`
- `open_declared`: `Set<String>`
- `open_withdrawn`: `Set<String>`
- `open_used`: `Set<String>`
- `release_owed`: `Set<String>`
- `image_known`: `Bool`
- `image`: `Set<String>`

## Inputs
- `Open`(keeps_document: Bool, row_limit: u64)
- `BeginRecordRead`
- `AdoptRow`(row: String, slot: String, kind: WorkDeclaredRowKind, mob: String, incarnation: String, authority: String, generation: u64, used: Bool)
- `EndRecordRead`(revision: u64, readable: Bool, speaking: WorkDeclaredSpeaking)
- `Declare`(row: String, slot: String, kind: WorkDeclaredRowKind, mob: String, incarnation: String, authority: String, seat_now: WorkDeclaredSeatNow, slot_seat_ended: Bool, rests_on_seat_end: Bool, earlier_seat: WorkDeclaredEarlierSeat)
- `Withdraw`(slot: String)
- `UseRow`(row: String, slot: String)
- `ReleaseWithMob`(mob: String, ended: WorkDeclaredMobEnded, ended_incarnation: String, mob_now: WorkDeclaredMobNow, standing_incarnation: String)
- `WriteWritten`
- `WriteNotWritten`
- `WriteOutcomeNotKnown`

## Signals

## Effects
- `RecordAdopted`(revision: u64, image: Set<String>)
- `RecordAdoptedNoImage`(revision: u64)
- `RecordHeldNotReadable`
- `RowStands`(generation: u64)
- `NothingToWithdraw`
- `RowsKept`(image: Set<String>)
- `ReleaseOwed`(image: Set<String>)
- `RecordWriteRequested`(revision: u64, image: Set<String>)
- `WriteLanded`(revision: u64, image: Set<String>)
- `WriteDidNotLand`(image: Set<String>)
- `WriteLeftOpen`(image: Set<String>)
- `InputRefused`(reason: WorkDeclaredRowsLifecycleRefusal)
- `InputInvalid`(reason: WorkDeclaredRowsLifecycleInvalid)

## Helpers
- `work_row_read`(speaks: Bool, seated: Bool, same_seat: Bool, other_incarnation: Bool, ended: Bool, end_unknown: Bool, place: WorkImagePlace) -> `WorkRowRead`
- `work_grants_conflict`(restricted: Bool, other_restricted: Bool, same_name: Bool, same_holder: Bool, same_work: Bool, overlap: Bool) -> `Bool`
- `work_grant_read`(seat: WorkRowRead, conflict: Bool, deadline_reached: Bool) -> `WorkRowRead`
- `work_row_choice`(kind: WorkDeclaredRowKind, prior_unknown: Bool, reading: WorkRowRead) -> `WorkRowChoice`
- `work_used_generation`(reading: WorkRowRead, observed: u64, requested: u64) -> `Bool`
- `slot_holds_authority`(slot_rows: Map<String, String>, authorities: Map<String, String>, slot: String, authority: String) -> `Bool`
- `slot_row_is_used`(slot_rows: Map<String, String>, used: Set<String>, slot: String) -> `Bool`
- `slot_row_is_owed`(slot_rows: Map<String, String>, owed: Set<String>, slot: String) -> `Bool`
- `replaces_the_slots_row`(slot_rows: Map<String, String>, authorities: Map<String, String>, used: Set<String>, slot: String, authority: String, slot_seat_ended: Bool) -> `Bool`
- `basis_holds`(rests_on_seat_end: Bool, earlier_seat: WorkDeclaredEarlierSeat) -> `Bool`
- `kind_is_full`(grants: Set<String>, successions: Set<String>, limit: u64, kind: WorkDeclaredRowKind) -> `Bool`
- `rows_within`(generations: Map<String, u64>, revision: u64) -> `Bool`
- `holds`(rows: Set<String>, row: String) -> `Bool`
- `named_by_release`(mobs: Map<String, String>, incarnations: Map<String, String>, row: String, mob: String, ended: WorkDeclaredMobEnded, ended_incarnation: String) -> `Bool`
- `a_row_is_named`(declared: Set<String>, mobs: Map<String, String>, incarnations: Map<String, String>, mob: String, ended: WorkDeclaredMobEnded, ended_incarnation: String) -> `Bool`
- `released_with_mob`(mobs: Map<String, String>, incarnations: Map<String, String>, row: String, mob: String, ended: WorkDeclaredMobEnded, ended_incarnation: String, mob_now: WorkDeclaredMobNow, standing_incarnation: String) -> `Bool`
- `a_row_is_released`(declared: Set<String>, mobs: Map<String, String>, incarnations: Map<String, String>, mob: String, ended: WorkDeclaredMobEnded, ended_incarnation: String, mob_now: WorkDeclaredMobNow, standing_incarnation: String) -> `Bool`
- `owed_and_named`(owed: Set<String>, mobs: Map<String, String>, incarnations: Map<String, String>, row: String, mob: String, ended: WorkDeclaredMobEnded, ended_incarnation: String) -> `Bool`
- `owed_named_and_kept`(owed: Set<String>, mobs: Map<String, String>, incarnations: Map<String, String>, row: String, mob: String, ended: WorkDeclaredMobEnded, ended_incarnation: String, mob_now: WorkDeclaredMobNow, standing_incarnation: String) -> `Bool`

## Invariants
- `a_row_is_whole`
- `a_row_stands_in_one_place`
- `one_row_for_a_slot`
- `a_row_is_counted_under_its_kind`
- `generations_stand_within_the_revision`
- `a_record_does_not_go_back`
- `rows_are_open_only_under_a_write`
- `a_write_changes_rows_of_the_record`
- `the_image_is_the_record_without_its_open_rows`
- `no_image_while_the_record_is_not_read`
- `a_candidate_changes_nothing`
- `no_speaking_is_held_over_a_read`
- `no_row_without_a_read_record`
- `a_use_is_recorded_once`
- `no_image_states_a_row_whose_release_is_owed`

## Transitions
### `OpenRun`
- From: `Closed`
- On: `Open`(keeps_document, row_limit)
- To: `NotRead`

### `OpenAgainNotRead`
- From: `NotRead`
- On: `Open`(keeps_document, row_limit)
- Emits: `InputInvalid`
- To: `NotRead`

### `OpenAgainReading`
- From: `Reading`
- On: `Open`(keeps_document, row_limit)
- Emits: `InputInvalid`
- To: `Reading`

### `OpenAgainRead`
- From: `Read`
- On: `Open`(keeps_document, row_limit)
- Emits: `InputInvalid`
- To: `Read`

### `OpenAgainNotReadable`
- From: `NotReadable`
- On: `Open`(keeps_document, row_limit)
- Emits: `InputInvalid`
- To: `NotReadable`

### `OpenAgainWriting`
- From: `Writing`
- On: `Open`(keeps_document, row_limit)
- Emits: `InputInvalid`
- To: `Writing`

### `OpenAgainUnresolved`
- From: `Unresolved`
- On: `Open`(keeps_document, row_limit)
- Emits: `InputInvalid`
- To: `Unresolved`

### `BeginRecordReadNotRead`
- From: `NotRead`
- On: `BeginRecordRead`()
- To: `Reading`

### `BeginRecordReadNotReadable`
- From: `NotReadable`
- On: `BeginRecordRead`()
- To: `Reading`

### `BeginRecordReadRead`
- From: `Read`
- On: `BeginRecordRead`()
- To: `Reading`

### `BeginRecordReadUnresolved`
- From: `Unresolved`
- On: `BeginRecordRead`()
- To: `Reading`

### `BeginRecordReadWriting`
- From: `Writing`
- On: `BeginRecordRead`()
- To: `Reading`

### `BeginRecordReadOutOfOrderClosed`
- From: `Closed`
- On: `BeginRecordRead`()
- Emits: `InputInvalid`
- To: `Closed`

### `BeginRecordReadOutOfOrderReading`
- From: `Reading`
- On: `BeginRecordRead`()
- Emits: `InputInvalid`
- To: `Reading`

### `AdoptRow`
- From: `Reading`
- On: `AdoptRow`(row, slot, kind, mob, incarnation, authority, generation, used)
- Guards:
  - `a_row_of_a_record`
- To: `Reading`

### `AdoptRowMalformed`
- From: `Reading`
- On: `AdoptRow`(row, slot, kind, mob, incarnation, authority, generation, used)
- Guards:
  - `no_row_of_a_record`
- To: `Reading`

### `AdoptRowOutOfOrderClosed`
- From: `Closed`
- On: `AdoptRow`(row, slot, kind, mob, incarnation, authority, generation, used)
- Emits: `InputInvalid`
- To: `Closed`

### `AdoptRowOutOfOrderNotRead`
- From: `NotRead`
- On: `AdoptRow`(row, slot, kind, mob, incarnation, authority, generation, used)
- Emits: `InputInvalid`
- To: `NotRead`

### `AdoptRowOutOfOrderRead`
- From: `Read`
- On: `AdoptRow`(row, slot, kind, mob, incarnation, authority, generation, used)
- Emits: `InputInvalid`
- To: `Read`

### `AdoptRowOutOfOrderNotReadable`
- From: `NotReadable`
- On: `AdoptRow`(row, slot, kind, mob, incarnation, authority, generation, used)
- Emits: `InputInvalid`
- To: `NotReadable`

### `AdoptRowOutOfOrderWriting`
- From: `Writing`
- On: `AdoptRow`(row, slot, kind, mob, incarnation, authority, generation, used)
- Emits: `InputInvalid`
- To: `Writing`

### `AdoptRowOutOfOrderUnresolved`
- From: `Unresolved`
- On: `AdoptRow`(row, slot, kind, mob, incarnation, authority, generation, used)
- Emits: `InputInvalid`
- To: `Unresolved`

### `EndRecordRead`
- From: `Reading`
- On: `EndRecordRead`(revision, readable, speaking)
- Guards:
  - `speaks`
  - `a_record`
- Emits: `RecordAdopted`
- To: `Read`

### `EndRecordReadByACandidate`
- From: `Reading`
- On: `EndRecordRead`(revision, readable, speaking)
- Guards:
  - `speaks_for_no_composition`
  - `a_record`
- Emits: `RecordAdopted`
- To: `Read`

### `EndRecordReadSpeakingNotRead`
- From: `Reading`
- On: `EndRecordRead`(revision, readable, speaking)
- Guards:
  - `speaking_not_read`
  - `a_record`
- Emits: `RecordAdoptedNoImage`
- To: `Read`

### `EndRecordReadNotReadable`
- From: `Reading`
- On: `EndRecordRead`(revision, readable, speaking)
- Guards:
  - `no_record`
- Emits: `RecordHeldNotReadable`
- To: `NotReadable`

### `EndRecordReadOutOfOrderClosed`
- From: `Closed`
- On: `EndRecordRead`(revision, readable, speaking)
- Emits: `InputInvalid`
- To: `Closed`

### `EndRecordReadOutOfOrderNotRead`
- From: `NotRead`
- On: `EndRecordRead`(revision, readable, speaking)
- Emits: `InputInvalid`
- To: `NotRead`

### `EndRecordReadOutOfOrderRead`
- From: `Read`
- On: `EndRecordRead`(revision, readable, speaking)
- Emits: `InputInvalid`
- To: `Read`

### `EndRecordReadOutOfOrderNotReadable`
- From: `NotReadable`
- On: `EndRecordRead`(revision, readable, speaking)
- Emits: `InputInvalid`
- To: `NotReadable`

### `EndRecordReadOutOfOrderWriting`
- From: `Writing`
- On: `EndRecordRead`(revision, readable, speaking)
- Emits: `InputInvalid`
- To: `Writing`

### `EndRecordReadOutOfOrderUnresolved`
- From: `Unresolved`
- On: `EndRecordRead`(revision, readable, speaking)
- Emits: `InputInvalid`
- To: `Unresolved`

### `DeclareByACandidate`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks_for_no_composition`
- Emits: `InputRefused`
- To: `Read`

### `DeclareSpeakingNotRead`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaking_not_read`
- Emits: `InputRefused`
- To: `Read`

### `DeclareRecordsKeepNothing`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `records_keep_nothing`
- Emits: `InputRefused`
- To: `Read`

### `DeclareMemberNotSeated`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `not_seated`
- Emits: `InputRefused`
- To: `Read`

### `DeclareSeatNotKnown`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `seat_not_known`
- Emits: `InputRefused`
- To: `Read`

### `DeclareEarlierSeatNotEnded`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `seated`
  - `the_earlier_seat_is_not_ended`
- Emits: `InputRefused`
- To: `Read`

### `DeclareEarlierSeatNotKnown`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `seated`
  - `the_earlier_seat_is_not_known`
- Emits: `InputRefused`
- To: `Read`

### `DeclareUnchanged`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `seated`
  - `the_basis_holds`
  - `the_same_authority_unused`
  - `no_release_is_owed`
- Emits: `RowStands`
- To: `Read`

### `DeclareReleaseOwed`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `seated`
  - `the_basis_holds`
  - `the_same_authority_unused`
  - `its_release_is_owed`
- Emits: `InputRefused`
- To: `Read`

### `DeclareNameInUse`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `seated`
  - `the_basis_holds`
  - `another_authority_stands`
- Emits: `InputRefused`
- To: `Read`

### `DeclareReplacing`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `seated`
  - `the_basis_holds`
  - `in_the_place_of_the_slots_row`
  - `a_new_reference`
- Emits: `RecordWriteRequested`
- To: `Writing`

### `DeclareTooManyRows`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `seated`
  - `the_basis_holds`
  - `an_empty_slot`
  - `the_kind_is_full`
- Emits: `InputRefused`
- To: `Read`

### `DeclareNew`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `seated`
  - `the_basis_holds`
  - `an_empty_slot`
  - `within_the_limit`
  - `a_new_reference`
- Emits: `RecordWriteRequested`
- To: `Writing`

### `DeclareRowReference`
- From: `Read`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `seated`
  - `the_basis_holds`
  - `would_be_written`
  - `a_known_reference`
- Emits: `InputInvalid`
- To: `Read`

### `DeclareOverNoRecord`
- From: `NotReadable`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Emits: `InputRefused`
- To: `NotReadable`

### `DeclareOutOfOrderClosed`
- From: `Closed`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Emits: `InputInvalid`
- To: `Closed`

### `DeclareOutOfOrderNotRead`
- From: `NotRead`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Emits: `InputInvalid`
- To: `NotRead`

### `DeclareOutOfOrderReading`
- From: `Reading`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Emits: `InputInvalid`
- To: `Reading`

### `DeclareOutOfOrderWriting`
- From: `Writing`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Emits: `InputInvalid`
- To: `Writing`

### `DeclareOutOfOrderUnresolved`
- From: `Unresolved`
- On: `Declare`(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
- Emits: `InputInvalid`
- To: `Unresolved`

### `WithdrawByACandidate`
- From: `Read`
- On: `Withdraw`(slot)
- Guards:
  - `speaks_for_no_composition`
- Emits: `InputRefused`
- To: `Read`

### `WithdrawSpeakingNotRead`
- From: `Read`
- On: `Withdraw`(slot)
- Guards:
  - `speaking_not_read`
- Emits: `InputRefused`
- To: `Read`

### `WithdrawRecordsKeepNothing`
- From: `Read`
- On: `Withdraw`(slot)
- Guards:
  - `speaks`
  - `records_keep_nothing`
- Emits: `InputRefused`
- To: `Read`

### `WithdrawNothing`
- From: `Read`
- On: `Withdraw`(slot)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `an_empty_slot`
- Emits: `NothingToWithdraw`
- To: `Read`

### `WithdrawRow`
- From: `Read`
- On: `Withdraw`(slot)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `the_slot_holds_a_row`
- Emits: `RecordWriteRequested`
- To: `Writing`

### `WithdrawOverNoRecord`
- From: `NotReadable`
- On: `Withdraw`(slot)
- Emits: `InputRefused`
- To: `NotReadable`

### `WithdrawOutOfOrderClosed`
- From: `Closed`
- On: `Withdraw`(slot)
- Emits: `InputInvalid`
- To: `Closed`

### `WithdrawOutOfOrderNotRead`
- From: `NotRead`
- On: `Withdraw`(slot)
- Emits: `InputInvalid`
- To: `NotRead`

### `WithdrawOutOfOrderReading`
- From: `Reading`
- On: `Withdraw`(slot)
- Emits: `InputInvalid`
- To: `Reading`

### `WithdrawOutOfOrderWriting`
- From: `Writing`
- On: `Withdraw`(slot)
- Emits: `InputInvalid`
- To: `Writing`

### `WithdrawOutOfOrderUnresolved`
- From: `Unresolved`
- On: `Withdraw`(slot)
- Emits: `InputInvalid`
- To: `Unresolved`

### `UseByACandidate`
- From: `Read`
- On: `UseRow`(row, slot)
- Guards:
  - `speaks_for_no_composition`
- Emits: `InputRefused`
- To: `Read`

### `UseSpeakingNotRead`
- From: `Read`
- On: `UseRow`(row, slot)
- Guards:
  - `speaking_not_read`
- Emits: `InputRefused`
- To: `Read`

### `UseRecordsKeepNothing`
- From: `Read`
- On: `UseRow`(row, slot)
- Guards:
  - `speaks`
  - `records_keep_nothing`
- Emits: `InputRefused`
- To: `Read`

### `UseNoSuchRow`
- From: `Read`
- On: `UseRow`(row, slot)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `not_the_slots_row`
- Emits: `InputRefused`
- To: `Read`

### `UseNotASuccession`
- From: `Read`
- On: `UseRow`(row, slot)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `the_slots_row`
  - `no_succession`
- Emits: `InputInvalid`
- To: `Read`

### `UseAlreadyUsed`
- From: `Read`
- On: `UseRow`(row, slot)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `the_slots_row`
  - `a_succession`
  - `used`
- Emits: `InputRefused`
- To: `Read`

### `UseReleaseOwed`
- From: `Read`
- On: `UseRow`(row, slot)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `the_slots_row`
  - `a_succession`
  - `not_used`
  - `its_release_is_owed`
- Emits: `InputRefused`
- To: `Read`

### `UseRow`
- From: `Read`
- On: `UseRow`(row, slot)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `the_slots_row`
  - `a_succession`
  - `not_used`
  - `no_release_is_owed`
- Emits: `RecordWriteRequested`
- To: `Writing`

### `UseOverNoRecord`
- From: `NotReadable`
- On: `UseRow`(row, slot)
- Emits: `InputRefused`
- To: `NotReadable`

### `UseOutOfOrderClosed`
- From: `Closed`
- On: `UseRow`(row, slot)
- Emits: `InputInvalid`
- To: `Closed`

### `UseOutOfOrderNotRead`
- From: `NotRead`
- On: `UseRow`(row, slot)
- Emits: `InputInvalid`
- To: `NotRead`

### `UseOutOfOrderReading`
- From: `Reading`
- On: `UseRow`(row, slot)
- Emits: `InputInvalid`
- To: `Reading`

### `UseOutOfOrderWriting`
- From: `Writing`
- On: `UseRow`(row, slot)
- Emits: `InputInvalid`
- To: `Writing`

### `UseOutOfOrderUnresolved`
- From: `Unresolved`
- On: `UseRow`(row, slot)
- Emits: `InputInvalid`
- To: `Unresolved`

### `ReleaseByACandidate`
- From: `Read`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Guards:
  - `speaks_for_no_composition`
- Emits: `InputRefused`
- To: `Read`

### `ReleaseSpeakingNotRead`
- From: `Read`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Guards:
  - `speaking_not_read`
- Emits: `InputRefused`
- To: `Read`

### `ReleaseRecordsKeepNothing`
- From: `Read`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Guards:
  - `speaks`
  - `records_keep_nothing`
- Emits: `InputRefused`
- To: `Read`

### `ReleaseNothing`
- From: `Read`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `no_row_is_released`
  - `no_release_is_owed`
- Emits: `RowsKept`
- To: `Read`

### `ReleaseOwed`
- From: `Read`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `the_standing_was_not_read`
  - `a_row_is_named`
- Emits: `ReleaseOwed`
- To: `Read`

### `ReleaseRows`
- From: `Read`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Guards:
  - `speaks`
  - `keeps_the_document`
  - `a_row_is_released`
- Emits: `RecordWriteRequested`
- To: `Writing`

### `ReleaseOverNoRecord`
- From: `NotReadable`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Emits: `InputRefused`
- To: `NotReadable`

### `ReleaseOutOfOrderClosed`
- From: `Closed`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Emits: `InputInvalid`
- To: `Closed`

### `ReleaseOutOfOrderNotRead`
- From: `NotRead`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Emits: `InputInvalid`
- To: `NotRead`

### `ReleaseOutOfOrderReading`
- From: `Reading`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Emits: `InputInvalid`
- To: `Reading`

### `ReleaseOutOfOrderWriting`
- From: `Writing`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Emits: `InputInvalid`
- To: `Writing`

### `ReleaseOutOfOrderUnresolved`
- From: `Unresolved`
- On: `ReleaseWithMob`(mob, ended, ended_incarnation, mob_now, standing_incarnation)
- Emits: `InputInvalid`
- To: `Unresolved`

### `WriteWritten`
- From: `Writing`
- On: `WriteWritten`()
- Emits: `WriteLanded`
- To: `Read`

### `WriteWrittenOutOfOrderClosed`
- From: `Closed`
- On: `WriteWritten`()
- Emits: `InputInvalid`
- To: `Closed`

### `WriteWrittenOutOfOrderNotRead`
- From: `NotRead`
- On: `WriteWritten`()
- Emits: `InputInvalid`
- To: `NotRead`

### `WriteWrittenOutOfOrderReading`
- From: `Reading`
- On: `WriteWritten`()
- Emits: `InputInvalid`
- To: `Reading`

### `WriteWrittenOutOfOrderRead`
- From: `Read`
- On: `WriteWritten`()
- Emits: `InputInvalid`
- To: `Read`

### `WriteWrittenOutOfOrderNotReadable`
- From: `NotReadable`
- On: `WriteWritten`()
- Emits: `InputInvalid`
- To: `NotReadable`

### `WriteWrittenOutOfOrderUnresolved`
- From: `Unresolved`
- On: `WriteWritten`()
- Emits: `InputInvalid`
- To: `Unresolved`

### `WriteNotWritten`
- From: `Writing`
- On: `WriteNotWritten`()
- Emits: `WriteDidNotLand`
- To: `Read`

### `WriteNotWrittenOutOfOrderClosed`
- From: `Closed`
- On: `WriteNotWritten`()
- Emits: `InputInvalid`
- To: `Closed`

### `WriteNotWrittenOutOfOrderNotRead`
- From: `NotRead`
- On: `WriteNotWritten`()
- Emits: `InputInvalid`
- To: `NotRead`

### `WriteNotWrittenOutOfOrderReading`
- From: `Reading`
- On: `WriteNotWritten`()
- Emits: `InputInvalid`
- To: `Reading`

### `WriteNotWrittenOutOfOrderRead`
- From: `Read`
- On: `WriteNotWritten`()
- Emits: `InputInvalid`
- To: `Read`

### `WriteNotWrittenOutOfOrderNotReadable`
- From: `NotReadable`
- On: `WriteNotWritten`()
- Emits: `InputInvalid`
- To: `NotReadable`

### `WriteNotWrittenOutOfOrderUnresolved`
- From: `Unresolved`
- On: `WriteNotWritten`()
- Emits: `InputInvalid`
- To: `Unresolved`

### `WriteOutcomeNotKnown`
- From: `Writing`
- On: `WriteOutcomeNotKnown`()
- Emits: `WriteLeftOpen`
- To: `Unresolved`

### `WriteOutcomeNotKnownOutOfOrderClosed`
- From: `Closed`
- On: `WriteOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Closed`

### `WriteOutcomeNotKnownOutOfOrderNotRead`
- From: `NotRead`
- On: `WriteOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `NotRead`

### `WriteOutcomeNotKnownOutOfOrderReading`
- From: `Reading`
- On: `WriteOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Reading`

### `WriteOutcomeNotKnownOutOfOrderRead`
- From: `Read`
- On: `WriteOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Read`

### `WriteOutcomeNotKnownOutOfOrderNotReadable`
- From: `NotReadable`
- On: `WriteOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `NotReadable`

### `WriteOutcomeNotKnownOutOfOrderUnresolved`
- From: `Unresolved`
- On: `WriteOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Unresolved`

## Coverage
### Code Anchors
- `work_declared_rows_lifecycle` (machine `WorkDeclaredRowsLifecycleMachine`): `crates/meerkat-workgraph/src/machines/work_declared_rows_lifecycle.rs` — WorkDeclaredRowsLifecycleMachine owns a host's record of declared register rows (decision grants and successions) of one host realm: which rows the record holds and at which generation, one row for a slot, and which succession rows a take-over has used; what each read of the record states of the launch (it speaks for its composition, it does not, or that was not read), held from the end of one read to the beginning of the next and by nothing else; a declaration (refused over a record that could not be read, in a launch that speaks for no composition or of which that was not read, where the records keep nothing, where the member is not seated or its seat could not be read, where a succession rests on the end of an earlier seat that is not known to have ended, under a name whose other row's seat stands, and over the limit of rows of its kind; unchanged for the authority the slot holds in a row that is not used and whose release is not owed, refused where it is owed; a replacement of a row whose seat ended and of a used row); a withdrawal; the use of a succession row by a take-over, once; the release of a mob's rows at its end, by the incarnation that ended and the one that stands now, owed where it could not be read whether a mob stands under the id; the three ends of a write of the record, with the rows a write of no known outcome leaves open until the record is read again, and a read taken over a write under way as that end; and the image of the record the loads of the host's mobs answer from, which loses a row where the write that takes it out begins, gains a row only where the write that makes it is known to have written, holds no used row and no row whose release is owed, and is not stated while the record is not read or it was not read whether the launch speaks. Every input carries what the shell read as raw facts, rows and slots are references the machine compares and never reads, and an input out of its order is no input of the lifecycle

### Scenarios
- `work_declared_rows_open` — work_declared_rows_lifecycle_machine.rs::the_run_is_opened_once opens a run with what the open states and answers a second open as no input in whatever phase
- `work_declared_rows_record_read` — work_declared_rows_lifecycle_machine.rs::a_read_exchanges_every_row_for_the_record hands in a record's grants and successions and takes them as the rows at the record's revision with every one of them in the image, states no image while the next read is handed in, holds after it only what the record holds then, and takes a record with no document as a record of no row at revision 0
- `work_declared_rows_not_readable` — work_declared_rows_lifecycle_machine.rs::a_read_that_failed_or_is_no_record_states_no_image holds no row and states no image after a read that failed and after one whose rows are no record (a reference twice, two rows for a slot, a row with no generation, a generation later than the revision), refuses a declaration, a withdrawal and a release over it, and states the image again at the next read that ends as a record
- `work_declared_rows_record_does_not_go_back` — work_declared_rows_lifecycle_machine.rs::a_record_does_not_go_back_inside_one_run holds the highest revision the run read as a record, whatever the read stated of the launch, across the begin of the next read; ends a read of a document of a lower revision, and of no document where a record stood, as not readable with no row and no image; takes a read at that revision as a record again; and raises the mark for a write only where it is known to have written, not where it is staged, known not to have written or of no known outcome, after which a read that finds the record where it stood before the write is a record
- `work_declared_rows_candidate` — work_declared_rows_lifecycle_machine.rs::a_launch_that_speaks_for_no_composition_reads_and_changes_nothing lets a launch that speaks for no composition read the record as often as it is asked, holds the rows it read and puts none of them in an image, and refuses its declaration, its withdrawal, its use and its release
- `work_declared_rows_declare_refusals` — work_declared_rows_lifecycle_machine.rs::a_declaration_is_refused_in_the_order_of_its_checks refuses a declaration and a withdrawal where the records keep nothing before the seat is looked at, and a declaration for a member that is not seated or whose seat could not be read before the slot is: over the same authority, over another one, and at the limit
- `work_declared_rows_declare` — work_declared_rows_lifecycle_machine.rs::a_declared_row_enters_the_record_and_the_image_when_its_write_is_written asks for the record's write at the next revision for a declaration into an empty slot, holds the row in no record and in no image while the write is under way, and at a write known to have written takes it as a row of its kind with that revision as its generation and puts it in the image
- `work_declared_rows_same_authority` — work_declared_rows_lifecycle_machine.rs::the_same_authority_declared_again_is_unchanged_and_another_is_refused_while_its_seat_stands answers the generation of the row that stands, where it is not used, for a declaration of the authority its slot holds and writes nothing, whatever is said of the slot's seat, and refuses another authority under the name while the seat of the row that stands there is not known to have ended
- `work_declared_rows_replace` — work_declared_rows_lifecycle_machine.rs::a_row_whose_seat_ended_is_replaced_under_its_slot for another authority under a name whose row's seat ended asks for a write that makes the declared row and takes the old one out, which leaves the image at once; at a write known not to have written the old row stands and is in the image again and the declared row is dropped; at a write known to have written the old row is gone and the declared row is the slot's row with the new revision as its generation
- `work_declared_rows_row_reference` — work_declared_rows_lifecycle_machine.rs::a_reference_that_names_a_row_is_no_reference_of_a_new_row answers a declaration that would be written, into an empty slot or in the place of a row whose seat ended, under a reference that names a row already as no input
- `work_declared_rows_limit` — work_declared_rows_lifecycle_machine.rs::no_row_is_declared_into_an_empty_slot_over_the_limit_of_its_kind refuses a declaration into an empty slot where the record holds as many rows of its kind as it may, counts grants and successions each for itself, and takes a replacement and the same authority declared again at the limit
- `work_declared_rows_withdraw` — work_declared_rows_lifecycle_machine.rs::a_withdrawal_takes_the_row_out_of_the_image_at_once answers a withdrawal of a slot that holds no row as nothing to withdraw; for a slot that holds one asks for the record's write and takes the row out of the image where that write begins and out of the record where it is known to have written, after which the same authority declared again is a row of a new generation
- `work_declared_rows_open_write` — work_declared_rows_lifecycle_machine.rs::a_write_of_no_known_outcome_leaves_its_rows_open_until_the_record_is_read_again keeps the rows of a write whose own call did not say whether it committed open: a withdrawn row stays out of the image and a declared row stays in none, nothing but a read is taken next, and the read decides (the withdrawn row is in the image again where the write had not landed and gone where it had; the declared row is in the image where it had landed and absent where it had not); a read that fails over an open write states no image
- `work_declared_rows_release` — work_declared_rows_lifecycle_machine.rs::a_release_takes_out_the_rows_of_the_ended_incarnation at the end of a mob takes out the rows of that mob whose seat is of the incarnation that ended, grants and successions alike, and every row of the mob where the ended incarnation is not known; keeps a row whose own incarnation stands now, the rows of a later incarnation and of another mob; writes nothing where the release names no row of the record, whatever was read of the mob that stands; and is refused in a run whose records keep nothing
- `work_declared_rows_speaking` — work_declared_rows_lifecycle_machine.rs::whether_the_launch_speaks_is_stated_by_each_read_and_kept_by_none takes from the end of each read what it states of the launch and holds it until the next read begins: a read that did not state it takes the rows, states no image and has every change refused; the next read that states it speaks states the image and takes a change; one that states it does not speak states an image of no row and has a change refused as a candidate's; refused, answered and refused again over one value, which is marked by none of them; and a read that failed holds nothing of the launch
- `work_declared_rows_read_over_write` — work_declared_rows_lifecycle_machine.rs::a_read_is_taken_over_a_write_under_way_as_its_end_with_no_known_outcome takes a read while a write is under way and begins it exactly as a read over a write that ended with no known outcome: nothing stays open, no row is held, no image is stated, and the read decides (a withdrawn row is in the image again where the write had not landed, a declared row is in it where the write had landed); an end reported for that write afterwards is no input
- `work_declared_rows_use` — work_declared_rows_lifecycle_machine.rs::a_succession_row_is_used_once_and_never_answered_as_unchanged_again records a succession row as used by one write of the record: the use names the generation it stood on (another generation and an empty slot are refused, a grant is no row a take-over uses), the row leaves the image where the write begins, is used only where the write is known to have written and is in the image again where it is known not to have; a second use is refused; the same declaration again over the used row is a new row of a new generation and never unchanged, after which the used generation is refused for good; a release takes a used row out as any other; and a record that states a grant as used is no record
- `work_declared_rows_owed_release` — work_declared_rows_lifecycle_machine.rs::a_release_that_could_not_read_the_standing_is_owed_until_one_that_can_settles_it where it could not be read whether a mob stands under the id keeps the rows the release names in the record, where they count against the limit of their kind, marks their release as owed and takes them out of the image at once, writing nothing; refuses a take-over's use of an owed row and the same declaration again over one; keeps the mark across a read and across a read that failed, with the owed rows in no image; does not settle it by a release that names another incarnation; settles it by a release that reads the standing, whose write takes the rows out (owed until that write is known to have written) or which finds the incarnation standing and puts the rows in the image again; and drops the mark of a row that is withdrawn or that the record no longer holds
- `work_declared_rows_earlier_seat` — work_declared_rows_lifecycle_machine.rs::a_succession_on_the_earlier_seats_end_is_declared_only_where_that_seat_ended refuses a succession that rests on the end of the earlier seat where that seat is not ended, and as a seat that could not be read where it could not be read, after the declared member's own seat and before the slot is looked at; declares it where the seat ended; and does not ask it of a declaration that does not rest on it
- `work_declared_rows_totality` — work_declared_rows_lifecycle_machine.rs::every_phase_answers_every_input gives every input to a machine in each of the seven phases: each has an arm, answers at most once, and an input that is refused or is no input of the lifecycle changes nothing
