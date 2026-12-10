# WorkExchangeLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::work_exchange_lifecycle`

## State
- Phase enum: `Closed | Candidate | Refused | Idle | Reading | Declaring | Marked | Unresolved | Settling`
- `speaks`: `Bool`
- `keeps_document`: `Bool`
- `withdrawn_limit`: `u64`
- `record`: `WorkExchangeRecordReading`
- `read_malformed`: `Bool`
- `revision`: `u64`
- `row_pair`: `Map<String, String>`
- `row_generation`: `Map<String, u64>`
- `row_offering_mob`: `Map<String, String>`
- `row_accepting_mob`: `Map<String, String>`
- `row_offerers`: `Map<String, WorkExchangeOfferers>`
- `row_offerer_members`: `Map<String, Set<String>>`
- `row_acceptor`: `Map<String, String>`
- `row_route`: `Map<String, WorkExchangeRoute>`
- `row_route_name`: `Map<String, String>`
- `row_withdrawn_at`: `Map<String, u64>`
- `in_force_set`: `Set<String>`
- `withdrawn_set`: `Set<String>`
- `staged_set`: `Set<String>`
- `in_force_row`: `Map<String, String>`
- `settled_generation`: `Map<String, u64>`
- `launch`: `WorkExchangeLaunchStanding`
- `launch_revision`: `Option<u64>`
- `pinned_revision`: `u64`
- `staged_revision`: `u64`
- `for_launch`: `Bool`
- `declared_pairs`: `Set<String>`
- `declaration_differs`: `Bool`
- `to_withdraw`: `Set<String>`
- `content_changed`: `Set<String>`
- `staged_naming`: `Set<String>`
- `staged_naming_mobs`: `Set<String>`
- `staged_naming_mob`: `Map<String, String>`
- `staged_naming_name`: `Map<String, String>`
- `marked_rows`: `Set<String>`
- `naming`: `Set<String>`
- `naming_mobs`: `Set<String>`
- `naming_mob`: `Map<String, String>`
- `naming_name`: `Map<String, String>`
- `settling`: `Set<String>`
- `accepting_seat`: `Map<String, String>`
- `accepting_mob`: `Map<String, String>`
- `accepting_name`: `Map<String, String>`
- `offering_seat`: `Map<String, String>`
- `offering_mob`: `Map<String, String>`
- `offering_name`: `Map<String, String>`

## Inputs
- `Open`(speaks: Bool, keeps_document: Bool, withdrawn_limit: u64)
- `BeginRecordRead`
- `AdoptRow`(row: String, pair: String, generation: u64, standing: WorkExchangeRowStanding, withdrawn_at: u64, offering_mob: String, accepting_mob: String, offerers: WorkExchangeOfferers, offerer_members: Set<String>, acceptor: String, route: WorkExchangeRoute, route_name: String)
- `AdoptSettled`(row: String, pair: String, generation: u64)
- `EndRecordRead`(revision: u64, readable: Bool)
- `BeginDeclaration`(revision: u64, for_launch: Bool, another_gateways_row: Bool)
- `DeclareRow`(pair: String, row: String, new_row: String, offering_mob: String, accepting_mob: String, offerers: WorkExchangeOfferers, offerer_members: Set<String>, acceptor: String, acceptor_member: String, same_content: Bool)
- `JudgeDeclaration`
- `AbandonDeclaration`
- `MarkApply`
- `PinUnchanged`(accepting: Map<String, String>, offering: Map<String, String>, member_mob: Map<String, String>, member_name: Map<String, String>, read_at: Map<String, u64>, now: Map<String, u64>)
- `ConcludeLaunch`
- `ApplyWritten`(accepting: Map<String, String>, offering: Map<String, String>, member_mob: Map<String, String>, member_name: Map<String, String>, read_at: Map<String, u64>, now: Map<String, u64>)
- `LaunchWritten`
- `ApplyNotWritten`
- `ApplyOutcomeNotKnown`
- `SettleWithdrawn`(row: String, sending_graph: WorkExchangeGraphReading, receiving_graph: WorkExchangeGraphReading)
- `SettleWritten`
- `SettleNotSettled`(end: WorkExchangeWriteEnd)
- `MobLoadBegan`(mob: String)
- `MobLoaded`(mob: String)
- `ClassifyRow`(row: String)
- `ClassifyUse`(pair: String, row: String, generation: u64, mob: String, usage: WorkExchangeUsage, member: String, counterpart: String, member_ref: String, seat: String)
- `ClassifyOffer`(mob: String, name: String, member_ref: String)
- `ClassifySever`(row: String, pair: String, generation: u64)
- `ClassifyChange`(another_gateways_row: Bool)
- `ClassifyTable`
- `ClassifyLaunch`

## Signals

## Effects
- `RecordAdopted`(revision: u64)
- `RecordHeldUnreadable`
- `LaunchStandingSet`(standing: WorkExchangeLaunchStanding)
- `LaunchRefused`(reason: WorkExchangeLaunchRefusal)
- `DeclarationJudged`(verdict: WorkExchangeDeclarationVerdict)
- `RecordWriteRequested`(revision: u64)
- `ApplyAnswered`(outcome: WorkExchangeApplyOutcome, accepting: Map<String, String>, offering: Map<String, String>)
- `ApplyEnded`(end: WorkExchangeWriteEnd)
- `SettleWriteRequested`(row: String)
- `RowSettled`
- `SettleEnded`(end: WorkExchangeWriteEnd)
- `RowInForce`(revision: u64)
- `RowPending`
- `RowNotInForce`
- `UseAdmitted`(generation: u64)
- `UseUndecided`(generation: u64)
- `UseNotAdmitted`
- `OfferAppliedInThisLoad`(seat: String)
- `OfferNotDeclared`
- `OfferNotApplied`
- `OfferNotKnown`
- `SeverMayBeAsked`
- `SeverMustNotBeAsked`
- `ChangeMayBegin`
- `TableDeclared`(revision: u64)
- `TableNotDeclared`
- `LaunchDeclarationStands`
- `LaunchDeclarationDoesNotStand`
- `InputRefused`(reason: WorkExchangeLifecycleRefusal)
- `InputInvalid`(reason: WorkExchangeLifecycleInvalid)

## Helpers
- `launch_declaration_stands`(record: WorkExchangeRecordReading, launch: WorkExchangeLaunchStanding, launch_revision: Option<u64>, revision: u64) -> `Bool`
- `declared_in_this_run`(record: WorkExchangeRecordReading, pinned_revision: u64, launch: WorkExchangeLaunchStanding, launch_revision: Option<u64>, revision: u64) -> `Bool`
- `in_force_names_acceptor`(accepting_mobs: Map<String, String>, acceptors: Map<String, String>, routes: Map<String, WorkExchangeRoute>, in_force: Set<String>, mob: String, name: String) -> `Bool`
- `pinned_row_names_acceptor`(accepting_mobs: Map<String, String>, acceptors: Map<String, String>, routes: Map<String, WorkExchangeRoute>, generations: Map<String, u64>, in_force: Set<String>, pinned_revision: u64, mob: String, name: String) -> `Bool`
- `off_settled`(settled: Map<String, u64>, pair: String, generation: u64) -> `Bool`
- `row_is_new`(pairs: Map<String, String>, generations: Map<String, u64>, settled: Map<String, u64>, row: String, pair: String, generation: u64) -> `Bool`
- `above_settled`(settled: Map<String, u64>, pair: String, generation: u64) -> `Bool`
- `settled_at_or_above`(settled: Map<String, u64>, pair: String, generation: u64) -> `Bool`
- `entry_is_new`(pairs: Map<String, String>, generations: Map<String, u64>, settled: Map<String, u64>, row: String, pair: String, generation: u64) -> `Bool`
- `raises_the_entry`(settled: Map<String, u64>, pairs: Map<String, String>, generations: Map<String, u64>, row: String) -> `Bool`
- `table_within`(generations: Map<String, u64>, withdrawn_at: Map<String, u64>, settled: Map<String, u64>, revision: u64) -> `Bool`
- `same_authority`(offering_mobs: Map<String, String>, accepting_mobs: Map<String, String>, kinds: Map<String, WorkExchangeOfferers>, members: Map<String, Set<String>>, acceptors: Map<String, String>, routes: Map<String, WorkExchangeRoute>, row: String, offering_mob: String, accepting_mob: String, offerers: WorkExchangeOfferers, offerer_members: Set<String>, acceptor: String) -> `Bool`
- `names_acceptor`(accepting_mobs: Map<String, String>, acceptors: Map<String, String>, routes: Map<String, WorkExchangeRoute>, skip: Set<String>, mob: String, name: String) -> `Bool`
- `lets_offer`(offering_mobs: Map<String, String>, kinds: Map<String, WorkExchangeOfferers>, members: Map<String, Set<String>>, routes: Map<String, WorkExchangeRoute>, skip: Set<String>, mob: String, name: String) -> `Bool`
- `row_lets_offer`(kinds: Map<String, WorkExchangeOfferers>, members: Map<String, Set<String>>, row: String, name: String) -> `Bool`
- `row_admits`(offering_mobs: Map<String, String>, accepting_mobs: Map<String, String>, kinds: Map<String, WorkExchangeOfferers>, members: Map<String, Set<String>>, acceptors: Map<String, String>, routes: Map<String, WorkExchangeRoute>, row: String, mob: String, usage: WorkExchangeUsage, member: String, counterpart: String) -> `Bool`

## Invariants
- `a_row_stands_in_one_place`
- `a_row_is_whole`
- `withdrawn_rows_say_when`
- `one_row_in_force_for_a_pair`
- `generations_stand_within_the_revision`
- `no_table_holds_no_row`
- `a_settled_row_is_gone`
- `a_declaration_is_staged_only_inside_an_apply`
- `rows_are_marked_only_by_an_apply`
- `a_newly_named_member_is_named_by_no_standing_row`
- `a_write_is_of_a_higher_revision`
- `a_settle_names_one_withdrawn_row`
- `a_candidate_changes_nothing`
- `a_change_stands_on_a_read_record`
- `an_apply_is_of_records_that_keep_it`
- `a_change_is_made_by_a_launch_that_speaks`
- `a_standing_names_its_launch`
- `a_mark_is_whole`
- `a_mark_names_a_declared_member`

## Transitions
### `OpenSpeaking`
- From: `Closed`
- On: `Open`(speaks, keeps_document, withdrawn_limit)
- Guards:
  - `speaks_for_its_composition`
- To: `Idle`

### `OpenCandidate`
- From: `Closed`
- On: `Open`(speaks, keeps_document, withdrawn_limit)
- Guards:
  - `speaks_for_no_composition`
- To: `Candidate`

### `OpenAgainCandidate`
- From: `Candidate`
- On: `Open`(speaks, keeps_document, withdrawn_limit)
- Emits: `InputInvalid`
- To: `Candidate`

### `OpenAgainRefused`
- From: `Refused`
- On: `Open`(speaks, keeps_document, withdrawn_limit)
- Emits: `InputInvalid`
- To: `Refused`

### `OpenAgainIdle`
- From: `Idle`
- On: `Open`(speaks, keeps_document, withdrawn_limit)
- Emits: `InputInvalid`
- To: `Idle`

### `OpenAgainReading`
- From: `Reading`
- On: `Open`(speaks, keeps_document, withdrawn_limit)
- Emits: `InputInvalid`
- To: `Reading`

### `OpenAgainDeclaring`
- From: `Declaring`
- On: `Open`(speaks, keeps_document, withdrawn_limit)
- Emits: `InputInvalid`
- To: `Declaring`

### `OpenAgainMarked`
- From: `Marked`
- On: `Open`(speaks, keeps_document, withdrawn_limit)
- Emits: `InputInvalid`
- To: `Marked`

### `OpenAgainUnresolved`
- From: `Unresolved`
- On: `Open`(speaks, keeps_document, withdrawn_limit)
- Emits: `InputInvalid`
- To: `Unresolved`

### `OpenAgainSettling`
- From: `Settling`
- On: `Open`(speaks, keeps_document, withdrawn_limit)
- Emits: `InputInvalid`
- To: `Settling`

### `BeginRecordReadIdle`
- From: `Idle`
- On: `BeginRecordRead`()
- To: `Reading`

### `BeginRecordReadUnresolved`
- From: `Unresolved`
- On: `BeginRecordRead`()
- To: `Reading`

### `BeginRecordReadCandidate`
- From: `Candidate`
- On: `BeginRecordRead`()
- Guards:
  - `not_read_yet`
- To: `Reading`

### `BeginRecordReadCandidateAgain`
- From: `Candidate`
- On: `BeginRecordRead`()
- Guards:
  - `read_already`
- Emits: `InputRefused`
- To: `Candidate`

### `BeginRecordReadOutOfOrderClosed`
- From: `Closed`
- On: `BeginRecordRead`()
- Emits: `InputInvalid`
- To: `Closed`

### `BeginRecordReadOutOfOrderRefused`
- From: `Refused`
- On: `BeginRecordRead`()
- Emits: `InputInvalid`
- To: `Refused`

### `BeginRecordReadOutOfOrderReading`
- From: `Reading`
- On: `BeginRecordRead`()
- Emits: `InputInvalid`
- To: `Reading`

### `BeginRecordReadOutOfOrderDeclaring`
- From: `Declaring`
- On: `BeginRecordRead`()
- Emits: `InputInvalid`
- To: `Declaring`

### `BeginRecordReadOutOfOrderMarked`
- From: `Marked`
- On: `BeginRecordRead`()
- Emits: `InputInvalid`
- To: `Marked`

### `BeginRecordReadOutOfOrderSettling`
- From: `Settling`
- On: `BeginRecordRead`()
- Emits: `InputInvalid`
- To: `Settling`

### `AdoptRowInForce`
- From: `Reading`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Guards:
  - `in_force`
  - `a_new_row`
  - `the_pair_has_no_row_in_force`
- To: `Reading`

### `AdoptRowWithdrawn`
- From: `Reading`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Guards:
  - `withdrawn`
  - `a_new_row`
  - `withdrawn_after_its_generation`
- To: `Reading`

### `AdoptRowInForceMalformed`
- From: `Reading`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Guards:
  - `in_force`
  - `no_row_of_a_table`
- To: `Reading`

### `AdoptRowWithdrawnMalformed`
- From: `Reading`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Guards:
  - `withdrawn`
  - `no_row_of_a_table`
- To: `Reading`

### `AdoptRowOutOfOrderClosed`
- From: `Closed`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Emits: `InputInvalid`
- To: `Closed`

### `AdoptRowOutOfOrderCandidate`
- From: `Candidate`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Emits: `InputInvalid`
- To: `Candidate`

### `AdoptRowOutOfOrderRefused`
- From: `Refused`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Emits: `InputInvalid`
- To: `Refused`

### `AdoptRowOutOfOrderIdle`
- From: `Idle`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Emits: `InputInvalid`
- To: `Idle`

### `AdoptRowOutOfOrderDeclaring`
- From: `Declaring`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Emits: `InputInvalid`
- To: `Declaring`

### `AdoptRowOutOfOrderMarked`
- From: `Marked`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Emits: `InputInvalid`
- To: `Marked`

### `AdoptRowOutOfOrderUnresolved`
- From: `Unresolved`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Emits: `InputInvalid`
- To: `Unresolved`

### `AdoptRowOutOfOrderSettling`
- From: `Settling`
- On: `AdoptRow`(row, pair, generation, standing, withdrawn_at, offering_mob, accepting_mob, offerers, offerer_members, acceptor, route, route_name)
- Emits: `InputInvalid`
- To: `Settling`

### `AdoptSettled`
- From: `Reading`
- On: `AdoptSettled`(row, pair, generation)
- Guards:
  - `a_new_entry`
- To: `Reading`

### `AdoptSettledMalformed`
- From: `Reading`
- On: `AdoptSettled`(row, pair, generation)
- Guards:
  - `no_entry_of_a_table`
- To: `Reading`

### `AdoptSettledOutOfOrderClosed`
- From: `Closed`
- On: `AdoptSettled`(row, pair, generation)
- Emits: `InputInvalid`
- To: `Closed`

### `AdoptSettledOutOfOrderCandidate`
- From: `Candidate`
- On: `AdoptSettled`(row, pair, generation)
- Emits: `InputInvalid`
- To: `Candidate`

### `AdoptSettledOutOfOrderRefused`
- From: `Refused`
- On: `AdoptSettled`(row, pair, generation)
- Emits: `InputInvalid`
- To: `Refused`

### `AdoptSettledOutOfOrderIdle`
- From: `Idle`
- On: `AdoptSettled`(row, pair, generation)
- Emits: `InputInvalid`
- To: `Idle`

### `AdoptSettledOutOfOrderDeclaring`
- From: `Declaring`
- On: `AdoptSettled`(row, pair, generation)
- Emits: `InputInvalid`
- To: `Declaring`

### `AdoptSettledOutOfOrderMarked`
- From: `Marked`
- On: `AdoptSettled`(row, pair, generation)
- Emits: `InputInvalid`
- To: `Marked`

### `AdoptSettledOutOfOrderUnresolved`
- From: `Unresolved`
- On: `AdoptSettled`(row, pair, generation)
- Emits: `InputInvalid`
- To: `Unresolved`

### `AdoptSettledOutOfOrderSettling`
- From: `Settling`
- On: `AdoptSettled`(row, pair, generation)
- Emits: `InputInvalid`
- To: `Settling`

### `EndRecordRead`
- From: `Reading`
- On: `EndRecordRead`(revision, readable)
- Guards:
  - `speaks`
  - `a_table`
- Emits: `RecordAdopted`
- To: `Idle`

### `EndRecordReadCandidate`
- From: `Reading`
- On: `EndRecordRead`(revision, readable)
- Guards:
  - `speaks_for_no_composition`
  - `a_table`
- Emits: `RecordAdopted`
- To: `Candidate`

### `EndRecordReadUnreadable`
- From: `Reading`
- On: `EndRecordRead`(revision, readable)
- Guards:
  - `speaks`
  - `no_table`
- Emits: `RecordHeldUnreadable`
- To: `Idle`

### `EndRecordReadUnreadableCandidate`
- From: `Reading`
- On: `EndRecordRead`(revision, readable)
- Guards:
  - `speaks_for_no_composition`
  - `no_table`
- Emits: `RecordHeldUnreadable`
- To: `Candidate`

### `EndRecordReadOutOfOrderClosed`
- From: `Closed`
- On: `EndRecordRead`(revision, readable)
- Emits: `InputInvalid`
- To: `Closed`

### `EndRecordReadOutOfOrderCandidate`
- From: `Candidate`
- On: `EndRecordRead`(revision, readable)
- Emits: `InputInvalid`
- To: `Candidate`

### `EndRecordReadOutOfOrderRefused`
- From: `Refused`
- On: `EndRecordRead`(revision, readable)
- Emits: `InputInvalid`
- To: `Refused`

### `EndRecordReadOutOfOrderIdle`
- From: `Idle`
- On: `EndRecordRead`(revision, readable)
- Emits: `InputInvalid`
- To: `Idle`

### `EndRecordReadOutOfOrderDeclaring`
- From: `Declaring`
- On: `EndRecordRead`(revision, readable)
- Emits: `InputInvalid`
- To: `Declaring`

### `EndRecordReadOutOfOrderMarked`
- From: `Marked`
- On: `EndRecordRead`(revision, readable)
- Emits: `InputInvalid`
- To: `Marked`

### `EndRecordReadOutOfOrderUnresolved`
- From: `Unresolved`
- On: `EndRecordRead`(revision, readable)
- Emits: `InputInvalid`
- To: `Unresolved`

### `EndRecordReadOutOfOrderSettling`
- From: `Settling`
- On: `EndRecordRead`(revision, readable)
- Emits: `InputInvalid`
- To: `Settling`

### `ApplyRouteNotServedCandidate`
- From: `Candidate`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `an_apply`
  - `a_row_of_another_gateway`
- Emits: `InputRefused`
- To: `Candidate`

### `ApplyRouteNotServedIdle`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `an_apply`
  - `a_row_of_another_gateway`
- Emits: `InputRefused`
- To: `Idle`

### `ApplyByACandidate`
- From: `Candidate`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `an_apply`
  - `rows_of_this_host`
- Emits: `InputRefused`
- To: `Candidate`

### `ApplyRecordsKeepNothing`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `an_apply`
  - `rows_of_this_host`
  - `records_keep_nothing`
- Emits: `InputRefused`
- To: `Idle`

### `ApplyOverUnreadable`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `an_apply`
  - `rows_of_this_host`
  - `records_keep_the_change`
  - `unreadable`
- Emits: `InputRefused`
- To: `Idle`

### `ApplyBeforeARead`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `an_apply`
  - `rows_of_this_host`
  - `records_keep_the_change`
  - `not_read`
- Emits: `InputInvalid`
- To: `Idle`

### `ApplyWithoutRevision`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `an_apply`
  - `rows_of_this_host`
  - `records_keep_the_change`
  - `read`
  - `no_revision`
- Emits: `InputInvalid`
- To: `Idle`

### `ApplyRollback`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `an_apply`
  - `rows_of_this_host`
  - `records_keep_the_change`
  - `read`
  - `a_revision`
  - `older_than_applied`
- Emits: `InputRefused`
- To: `Idle`

### `BeginApply`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `an_apply`
  - `rows_of_this_host`
  - `records_keep_the_change`
  - `read`
  - `a_revision`
  - `not_older_than_applied`
- To: `Declaring`

### `LaunchTakenTwiceCandidate`
- From: `Candidate`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `taken_already`
- Emits: `InputInvalid`
- To: `Candidate`

### `LaunchTakenTwiceIdle`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `taken_already`
- Emits: `InputInvalid`
- To: `Idle`

### `LaunchRouteNotServedCandidate`
- From: `Candidate`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `not_taken`
  - `a_row_of_another_gateway`
- Emits: `LaunchRefused`
- To: `Refused`

### `LaunchRouteNotServed`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `not_taken`
  - `a_row_of_another_gateway`
- Emits: `LaunchRefused`
- To: `Refused`

### `LaunchBeforeAReadCandidate`
- From: `Candidate`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `not_taken`
  - `rows_of_this_host`
  - `not_read`
- Emits: `InputInvalid`
- To: `Candidate`

### `LaunchBeforeAReadIdle`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `not_taken`
  - `rows_of_this_host`
  - `not_read`
- Emits: `InputInvalid`
- To: `Idle`

### `LaunchOverUnreadableCandidate`
- From: `Candidate`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `not_taken`
  - `rows_of_this_host`
  - `unreadable`
- Emits: `LaunchStandingSet`
- To: `Candidate`

### `LaunchOverUnreadableIdle`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `not_taken`
  - `rows_of_this_host`
  - `unreadable`
- Emits: `LaunchStandingSet`
- To: `Idle`

### `LaunchByACandidate`
- From: `Candidate`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `not_taken`
  - `rows_of_this_host`
  - `read`
- Emits: `LaunchStandingSet`
- To: `Candidate`

### `LaunchWithoutRevision`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `not_taken`
  - `rows_of_this_host`
  - `read`
  - `no_revision`
- Emits: `InputInvalid`
- To: `Idle`

### `LaunchOlderThanApplied`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `not_taken`
  - `rows_of_this_host`
  - `read`
  - `a_revision`
  - `older_than_applied`
- Emits: `LaunchStandingSet`
- To: `Idle`

### `BeginLaunch`
- From: `Idle`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Guards:
  - `the_launchs`
  - `not_taken`
  - `rows_of_this_host`
  - `read`
  - `a_revision`
  - `not_older_than_applied`
- To: `Declaring`

### `BeginDeclarationOutOfOrderClosed`
- From: `Closed`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Emits: `InputInvalid`
- To: `Closed`

### `BeginDeclarationOutOfOrderRefused`
- From: `Refused`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Emits: `InputInvalid`
- To: `Refused`

### `BeginDeclarationOutOfOrderReading`
- From: `Reading`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Emits: `InputInvalid`
- To: `Reading`

### `BeginDeclarationOutOfOrderDeclaring`
- From: `Declaring`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Emits: `InputInvalid`
- To: `Declaring`

### `BeginDeclarationOutOfOrderMarked`
- From: `Marked`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Emits: `InputInvalid`
- To: `Marked`

### `BeginDeclarationOutOfOrderUnresolved`
- From: `Unresolved`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Emits: `InputInvalid`
- To: `Unresolved`

### `BeginDeclarationOutOfOrderSettling`
- From: `Settling`
- On: `BeginDeclaration`(revision, for_launch, another_gateways_row)
- Emits: `InputInvalid`
- To: `Settling`

### `DeclareRowTwice`
- From: `Declaring`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Guards:
  - `declared_already`
- Emits: `InputInvalid`
- To: `Declaring`

### `DeclareRowAgainstAnotherRow`
- From: `Declaring`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Guards:
  - `not_declared_yet`
  - `another_row_is_in_force`
- Emits: `InputInvalid`
- To: `Declaring`

### `DeclareRowKept`
- From: `Declaring`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Guards:
  - `not_declared_yet`
  - `in_force_under_the_row`
  - `the_same_authority`
- To: `Declaring`

### `DeclareRowStaged`
- From: `Declaring`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Guards:
  - `not_declared_yet`
  - `a_higher_revision`
  - `not_held_in_force_with_this_authority`
  - `a_new_row`
- To: `Declaring`

### `DeclareRowStaleReference`
- From: `Declaring`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Guards:
  - `not_declared_yet`
  - `a_higher_revision`
  - `not_held_in_force_with_this_authority`
  - `a_known_row`
- Emits: `InputInvalid`
- To: `Declaring`

### `DeclareRowDiffers`
- From: `Declaring`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Guards:
  - `not_declared_yet`
  - `the_applied_revision`
  - `not_held_in_force_with_this_authority`
- To: `Declaring`

### `DeclareRowOutOfOrderClosed`
- From: `Closed`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Emits: `InputInvalid`
- To: `Closed`

### `DeclareRowOutOfOrderCandidate`
- From: `Candidate`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Emits: `InputInvalid`
- To: `Candidate`

### `DeclareRowOutOfOrderRefused`
- From: `Refused`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Emits: `InputInvalid`
- To: `Refused`

### `DeclareRowOutOfOrderIdle`
- From: `Idle`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Emits: `InputInvalid`
- To: `Idle`

### `DeclareRowOutOfOrderReading`
- From: `Reading`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Emits: `InputInvalid`
- To: `Reading`

### `DeclareRowOutOfOrderMarked`
- From: `Marked`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Emits: `InputInvalid`
- To: `Marked`

### `DeclareRowOutOfOrderUnresolved`
- From: `Unresolved`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Emits: `InputInvalid`
- To: `Unresolved`

### `DeclareRowOutOfOrderSettling`
- From: `Settling`
- On: `DeclareRow`(pair, row, new_row, offering_mob, accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
- Emits: `InputInvalid`
- To: `Settling`

### `JudgeUnchanged`
- From: `Declaring`
- On: `JudgeDeclaration`()
- Guards:
  - `the_applied_revision`
  - `the_rows_in_force`
- Emits: `DeclarationJudged`
- To: `Declaring`

### `JudgeConflict`
- From: `Declaring`
- On: `JudgeDeclaration`()
- Guards:
  - `the_applied_revision`
  - `other_rows_or_content`
- Emits: `DeclarationJudged`
- To: `Declaring`

### `JudgeTooManyWithdrawn`
- From: `Declaring`
- On: `JudgeDeclaration`()
- Guards:
  - `a_higher_revision`
  - `puts_a_row_in_force`
  - `over_the_limit`
- Emits: `DeclarationJudged`
- To: `Declaring`

### `JudgeStep`
- From: `Declaring`
- On: `JudgeDeclaration`()
- Guards:
  - `a_higher_revision`
  - `within_the_limit`
- Emits: `DeclarationJudged`
- To: `Declaring`

### `JudgeDeclarationOutOfOrderClosed`
- From: `Closed`
- On: `JudgeDeclaration`()
- Emits: `InputInvalid`
- To: `Closed`

### `JudgeDeclarationOutOfOrderCandidate`
- From: `Candidate`
- On: `JudgeDeclaration`()
- Emits: `InputInvalid`
- To: `Candidate`

### `JudgeDeclarationOutOfOrderRefused`
- From: `Refused`
- On: `JudgeDeclaration`()
- Emits: `InputInvalid`
- To: `Refused`

### `JudgeDeclarationOutOfOrderIdle`
- From: `Idle`
- On: `JudgeDeclaration`()
- Emits: `InputInvalid`
- To: `Idle`

### `JudgeDeclarationOutOfOrderReading`
- From: `Reading`
- On: `JudgeDeclaration`()
- Emits: `InputInvalid`
- To: `Reading`

### `JudgeDeclarationOutOfOrderMarked`
- From: `Marked`
- On: `JudgeDeclaration`()
- Emits: `InputInvalid`
- To: `Marked`

### `JudgeDeclarationOutOfOrderUnresolved`
- From: `Unresolved`
- On: `JudgeDeclaration`()
- Emits: `InputInvalid`
- To: `Unresolved`

### `JudgeDeclarationOutOfOrderSettling`
- From: `Settling`
- On: `JudgeDeclaration`()
- Emits: `InputInvalid`
- To: `Settling`

### `AbandonDeclaration`
- From: `Declaring`
- On: `AbandonDeclaration`()
- Guards:
  - `an_apply`
- To: `Idle`

### `AbandonLaunchDeclaration`
- From: `Declaring`
- On: `AbandonDeclaration`()
- Guards:
  - `the_launchs`
- Emits: `InputInvalid`
- To: `Declaring`

### `AbandonDeclarationOutOfOrderClosed`
- From: `Closed`
- On: `AbandonDeclaration`()
- Emits: `InputInvalid`
- To: `Closed`

### `AbandonDeclarationOutOfOrderCandidate`
- From: `Candidate`
- On: `AbandonDeclaration`()
- Emits: `InputInvalid`
- To: `Candidate`

### `AbandonDeclarationOutOfOrderRefused`
- From: `Refused`
- On: `AbandonDeclaration`()
- Emits: `InputInvalid`
- To: `Refused`

### `AbandonDeclarationOutOfOrderIdle`
- From: `Idle`
- On: `AbandonDeclaration`()
- Emits: `InputInvalid`
- To: `Idle`

### `AbandonDeclarationOutOfOrderReading`
- From: `Reading`
- On: `AbandonDeclaration`()
- Emits: `InputInvalid`
- To: `Reading`

### `AbandonDeclarationOutOfOrderMarked`
- From: `Marked`
- On: `AbandonDeclaration`()
- Emits: `InputInvalid`
- To: `Marked`

### `AbandonDeclarationOutOfOrderUnresolved`
- From: `Unresolved`
- On: `AbandonDeclaration`()
- Emits: `InputInvalid`
- To: `Unresolved`

### `AbandonDeclarationOutOfOrderSettling`
- From: `Settling`
- On: `AbandonDeclaration`()
- Emits: `InputInvalid`
- To: `Settling`

### `MarkApply`
- From: `Declaring`
- On: `MarkApply`()
- Guards:
  - `an_apply`
  - `a_higher_revision`
  - `within_the_limit`
- Emits: `RecordWriteRequested`
- To: `Marked`

### `MarkApplyAtTheAppliedRevision`
- From: `Declaring`
- On: `MarkApply`()
- Guards:
  - `an_apply`
  - `the_applied_revision`
- Emits: `InputInvalid`
- To: `Declaring`

### `MarkApplyOverTheLimit`
- From: `Declaring`
- On: `MarkApply`()
- Guards:
  - `an_apply`
  - `a_higher_revision`
  - `puts_a_row_in_force`
  - `over_the_limit`
- Emits: `InputInvalid`
- To: `Declaring`

### `MarkApplyForTheLaunch`
- From: `Declaring`
- On: `MarkApply`()
- Guards:
  - `the_launchs`
- Emits: `InputInvalid`
- To: `Declaring`

### `MarkApplyOutOfOrderClosed`
- From: `Closed`
- On: `MarkApply`()
- Emits: `InputInvalid`
- To: `Closed`

### `MarkApplyOutOfOrderCandidate`
- From: `Candidate`
- On: `MarkApply`()
- Emits: `InputInvalid`
- To: `Candidate`

### `MarkApplyOutOfOrderRefused`
- From: `Refused`
- On: `MarkApply`()
- Emits: `InputInvalid`
- To: `Refused`

### `MarkApplyOutOfOrderIdle`
- From: `Idle`
- On: `MarkApply`()
- Emits: `InputInvalid`
- To: `Idle`

### `MarkApplyOutOfOrderReading`
- From: `Reading`
- On: `MarkApply`()
- Emits: `InputInvalid`
- To: `Reading`

### `MarkApplyOutOfOrderMarked`
- From: `Marked`
- On: `MarkApply`()
- Emits: `InputInvalid`
- To: `Marked`

### `MarkApplyOutOfOrderUnresolved`
- From: `Unresolved`
- On: `MarkApply`()
- Emits: `InputInvalid`
- To: `Unresolved`

### `MarkApplyOutOfOrderSettling`
- From: `Settling`
- On: `MarkApply`()
- Emits: `InputInvalid`
- To: `Settling`

### `PinUnchanged`
- From: `Declaring`
- On: `PinUnchanged`(accepting, offering, member_mob, member_name, read_at, now)
- Guards:
  - `an_apply`
  - `the_applied_revision`
  - `the_rows_in_force`
- Emits: `ApplyAnswered`
- To: `Idle`

### `PinUnchangedOverAnotherDeclaration`
- From: `Declaring`
- On: `PinUnchanged`(accepting, offering, member_mob, member_name, read_at, now)
- Guards:
  - `an_apply`
  - `not_the_applied_declaration`
- Emits: `InputInvalid`
- To: `Declaring`

### `PinUnchangedForTheLaunch`
- From: `Declaring`
- On: `PinUnchanged`(accepting, offering, member_mob, member_name, read_at, now)
- Guards:
  - `the_launchs`
- Emits: `InputInvalid`
- To: `Declaring`

### `PinUnchangedOutOfOrderClosed`
- From: `Closed`
- On: `PinUnchanged`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Closed`

### `PinUnchangedOutOfOrderCandidate`
- From: `Candidate`
- On: `PinUnchanged`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Candidate`

### `PinUnchangedOutOfOrderRefused`
- From: `Refused`
- On: `PinUnchanged`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Refused`

### `PinUnchangedOutOfOrderIdle`
- From: `Idle`
- On: `PinUnchanged`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Idle`

### `PinUnchangedOutOfOrderReading`
- From: `Reading`
- On: `PinUnchanged`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Reading`

### `PinUnchangedOutOfOrderMarked`
- From: `Marked`
- On: `PinUnchanged`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Marked`

### `PinUnchangedOutOfOrderUnresolved`
- From: `Unresolved`
- On: `PinUnchanged`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Unresolved`

### `PinUnchangedOutOfOrderSettling`
- From: `Settling`
- On: `PinUnchanged`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Settling`

### `LaunchSameAsApplied`
- From: `Declaring`
- On: `ConcludeLaunch`()
- Guards:
  - `the_launchs`
  - `the_applied_revision`
  - `the_rows_in_force`
- Emits: `LaunchStandingSet`
- To: `Idle`

### `LaunchConflictsWithApplied`
- From: `Declaring`
- On: `ConcludeLaunch`()
- Guards:
  - `the_launchs`
  - `the_applied_revision`
  - `other_rows_or_content`
- Emits: `LaunchStandingSet`
- To: `Idle`

### `LaunchTooManyWithdrawn`
- From: `Declaring`
- On: `ConcludeLaunch`()
- Guards:
  - `the_launchs`
  - `a_higher_revision`
  - `puts_a_row_in_force`
  - `over_the_limit`
- Emits: `LaunchStandingSet`
- To: `Idle`

### `LaunchMarked`
- From: `Declaring`
- On: `ConcludeLaunch`()
- Guards:
  - `the_launchs`
  - `a_higher_revision`
  - `within_the_limit`
- Emits: `RecordWriteRequested`
- To: `Marked`

### `ConcludeLaunchForAnApply`
- From: `Declaring`
- On: `ConcludeLaunch`()
- Guards:
  - `an_apply`
- Emits: `InputInvalid`
- To: `Declaring`

### `ConcludeLaunchOutOfOrderClosed`
- From: `Closed`
- On: `ConcludeLaunch`()
- Emits: `InputInvalid`
- To: `Closed`

### `ConcludeLaunchOutOfOrderCandidate`
- From: `Candidate`
- On: `ConcludeLaunch`()
- Emits: `InputInvalid`
- To: `Candidate`

### `ConcludeLaunchOutOfOrderRefused`
- From: `Refused`
- On: `ConcludeLaunch`()
- Emits: `InputInvalid`
- To: `Refused`

### `ConcludeLaunchOutOfOrderIdle`
- From: `Idle`
- On: `ConcludeLaunch`()
- Emits: `InputInvalid`
- To: `Idle`

### `ConcludeLaunchOutOfOrderReading`
- From: `Reading`
- On: `ConcludeLaunch`()
- Emits: `InputInvalid`
- To: `Reading`

### `ConcludeLaunchOutOfOrderMarked`
- From: `Marked`
- On: `ConcludeLaunch`()
- Emits: `InputInvalid`
- To: `Marked`

### `ConcludeLaunchOutOfOrderUnresolved`
- From: `Unresolved`
- On: `ConcludeLaunch`()
- Emits: `InputInvalid`
- To: `Unresolved`

### `ConcludeLaunchOutOfOrderSettling`
- From: `Settling`
- On: `ConcludeLaunch`()
- Emits: `InputInvalid`
- To: `Settling`

### `ApplyWritten`
- From: `Marked`
- On: `ApplyWritten`(accepting, offering, member_mob, member_name, read_at, now)
- Guards:
  - `an_apply`
- Emits: `ApplyAnswered`
- To: `Idle`

### `ApplyWrittenForTheLaunch`
- From: `Marked`
- On: `ApplyWritten`(accepting, offering, member_mob, member_name, read_at, now)
- Guards:
  - `the_launchs`
- Emits: `InputInvalid`
- To: `Marked`

### `ApplyWrittenOutOfOrderClosed`
- From: `Closed`
- On: `ApplyWritten`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Closed`

### `ApplyWrittenOutOfOrderCandidate`
- From: `Candidate`
- On: `ApplyWritten`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Candidate`

### `ApplyWrittenOutOfOrderRefused`
- From: `Refused`
- On: `ApplyWritten`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Refused`

### `ApplyWrittenOutOfOrderIdle`
- From: `Idle`
- On: `ApplyWritten`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Idle`

### `ApplyWrittenOutOfOrderReading`
- From: `Reading`
- On: `ApplyWritten`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Reading`

### `ApplyWrittenOutOfOrderDeclaring`
- From: `Declaring`
- On: `ApplyWritten`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Declaring`

### `ApplyWrittenOutOfOrderUnresolved`
- From: `Unresolved`
- On: `ApplyWritten`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Unresolved`

### `ApplyWrittenOutOfOrderSettling`
- From: `Settling`
- On: `ApplyWritten`(accepting, offering, member_mob, member_name, read_at, now)
- Emits: `InputInvalid`
- To: `Settling`

### `LaunchWritten`
- From: `Marked`
- On: `LaunchWritten`()
- Guards:
  - `the_launchs`
- Emits: `LaunchStandingSet`
- To: `Idle`

### `LaunchWrittenForAnApply`
- From: `Marked`
- On: `LaunchWritten`()
- Guards:
  - `an_apply`
- Emits: `InputInvalid`
- To: `Marked`

### `LaunchWrittenOutOfOrderClosed`
- From: `Closed`
- On: `LaunchWritten`()
- Emits: `InputInvalid`
- To: `Closed`

### `LaunchWrittenOutOfOrderCandidate`
- From: `Candidate`
- On: `LaunchWritten`()
- Emits: `InputInvalid`
- To: `Candidate`

### `LaunchWrittenOutOfOrderRefused`
- From: `Refused`
- On: `LaunchWritten`()
- Emits: `InputInvalid`
- To: `Refused`

### `LaunchWrittenOutOfOrderIdle`
- From: `Idle`
- On: `LaunchWritten`()
- Emits: `InputInvalid`
- To: `Idle`

### `LaunchWrittenOutOfOrderReading`
- From: `Reading`
- On: `LaunchWritten`()
- Emits: `InputInvalid`
- To: `Reading`

### `LaunchWrittenOutOfOrderDeclaring`
- From: `Declaring`
- On: `LaunchWritten`()
- Emits: `InputInvalid`
- To: `Declaring`

### `LaunchWrittenOutOfOrderUnresolved`
- From: `Unresolved`
- On: `LaunchWritten`()
- Emits: `InputInvalid`
- To: `Unresolved`

### `LaunchWrittenOutOfOrderSettling`
- From: `Settling`
- On: `LaunchWritten`()
- Emits: `InputInvalid`
- To: `Settling`

### `ApplyNotWritten`
- From: `Marked`
- On: `ApplyNotWritten`()
- Guards:
  - `an_apply`
- Emits: `ApplyEnded`
- To: `Idle`

### `LaunchNotWritten`
- From: `Marked`
- On: `ApplyNotWritten`()
- Guards:
  - `the_launchs`
- Emits: `LaunchRefused`
- To: `Refused`

### `ApplyNotWrittenOutOfOrderClosed`
- From: `Closed`
- On: `ApplyNotWritten`()
- Emits: `InputInvalid`
- To: `Closed`

### `ApplyNotWrittenOutOfOrderCandidate`
- From: `Candidate`
- On: `ApplyNotWritten`()
- Emits: `InputInvalid`
- To: `Candidate`

### `ApplyNotWrittenOutOfOrderRefused`
- From: `Refused`
- On: `ApplyNotWritten`()
- Emits: `InputInvalid`
- To: `Refused`

### `ApplyNotWrittenOutOfOrderIdle`
- From: `Idle`
- On: `ApplyNotWritten`()
- Emits: `InputInvalid`
- To: `Idle`

### `ApplyNotWrittenOutOfOrderReading`
- From: `Reading`
- On: `ApplyNotWritten`()
- Emits: `InputInvalid`
- To: `Reading`

### `ApplyNotWrittenOutOfOrderDeclaring`
- From: `Declaring`
- On: `ApplyNotWritten`()
- Emits: `InputInvalid`
- To: `Declaring`

### `ApplyNotWrittenOutOfOrderUnresolved`
- From: `Unresolved`
- On: `ApplyNotWritten`()
- Emits: `InputInvalid`
- To: `Unresolved`

### `ApplyNotWrittenOutOfOrderSettling`
- From: `Settling`
- On: `ApplyNotWritten`()
- Emits: `InputInvalid`
- To: `Settling`

### `ApplyOutcomeNotKnown`
- From: `Marked`
- On: `ApplyOutcomeNotKnown`()
- Guards:
  - `an_apply`
- Emits: `ApplyEnded`
- To: `Unresolved`

### `LaunchOutcomeNotKnown`
- From: `Marked`
- On: `ApplyOutcomeNotKnown`()
- Guards:
  - `the_launchs`
- Emits: `LaunchRefused`
- To: `Refused`

### `ApplyOutcomeNotKnownOutOfOrderClosed`
- From: `Closed`
- On: `ApplyOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Closed`

### `ApplyOutcomeNotKnownOutOfOrderCandidate`
- From: `Candidate`
- On: `ApplyOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Candidate`

### `ApplyOutcomeNotKnownOutOfOrderRefused`
- From: `Refused`
- On: `ApplyOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Refused`

### `ApplyOutcomeNotKnownOutOfOrderIdle`
- From: `Idle`
- On: `ApplyOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Idle`

### `ApplyOutcomeNotKnownOutOfOrderReading`
- From: `Reading`
- On: `ApplyOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Reading`

### `ApplyOutcomeNotKnownOutOfOrderDeclaring`
- From: `Declaring`
- On: `ApplyOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Declaring`

### `ApplyOutcomeNotKnownOutOfOrderUnresolved`
- From: `Unresolved`
- On: `ApplyOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Unresolved`

### `ApplyOutcomeNotKnownOutOfOrderSettling`
- From: `Settling`
- On: `ApplyOutcomeNotKnown`()
- Emits: `InputInvalid`
- To: `Settling`

### `SettleByACandidate`
- From: `Candidate`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Emits: `InputRefused`
- To: `Candidate`

### `SettleRecordsKeepNothing`
- From: `Idle`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Guards:
  - `records_keep_nothing`
- Emits: `InputRefused`
- To: `Idle`

### `SettleOverUnreadable`
- From: `Idle`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Guards:
  - `records_keep_the_change`
  - `unreadable`
- Emits: `InputRefused`
- To: `Idle`

### `SettleBeforeARead`
- From: `Idle`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Guards:
  - `records_keep_the_change`
  - `not_read`
- Emits: `InputInvalid`
- To: `Idle`

### `SettleNoSuchRow`
- From: `Idle`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Guards:
  - `records_keep_the_change`
  - `read`
  - `not_withdrawn`
- Emits: `InputRefused`
- To: `Idle`

### `SettleHoldsOpenHalf`
- From: `Idle`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Guards:
  - `records_keep_the_change`
  - `read`
  - `withdrawn`
  - `a_graph_holds_an_open_half`
- Emits: `InputRefused`
- To: `Idle`

### `SettleWithdrawn`
- From: `Idle`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Guards:
  - `records_keep_the_change`
  - `read`
  - `withdrawn`
  - `no_graph_holds_an_open_half`
- Emits: `SettleWriteRequested`
- To: `Settling`

### `SettleWithdrawnOutOfOrderClosed`
- From: `Closed`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Emits: `InputInvalid`
- To: `Closed`

### `SettleWithdrawnOutOfOrderRefused`
- From: `Refused`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Emits: `InputInvalid`
- To: `Refused`

### `SettleWithdrawnOutOfOrderReading`
- From: `Reading`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Emits: `InputInvalid`
- To: `Reading`

### `SettleWithdrawnOutOfOrderDeclaring`
- From: `Declaring`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Emits: `InputInvalid`
- To: `Declaring`

### `SettleWithdrawnOutOfOrderMarked`
- From: `Marked`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Emits: `InputInvalid`
- To: `Marked`

### `SettleWithdrawnOutOfOrderUnresolved`
- From: `Unresolved`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Emits: `InputInvalid`
- To: `Unresolved`

### `SettleWithdrawnOutOfOrderSettling`
- From: `Settling`
- On: `SettleWithdrawn`(row, sending_graph, receiving_graph)
- Emits: `InputInvalid`
- To: `Settling`

### `SettleWritten`
- From: `Settling`
- On: `SettleWritten`()
- Emits: `RowSettled`
- To: `Idle`

### `SettleWrittenOutOfOrderClosed`
- From: `Closed`
- On: `SettleWritten`()
- Emits: `InputInvalid`
- To: `Closed`

### `SettleWrittenOutOfOrderCandidate`
- From: `Candidate`
- On: `SettleWritten`()
- Emits: `InputInvalid`
- To: `Candidate`

### `SettleWrittenOutOfOrderRefused`
- From: `Refused`
- On: `SettleWritten`()
- Emits: `InputInvalid`
- To: `Refused`

### `SettleWrittenOutOfOrderIdle`
- From: `Idle`
- On: `SettleWritten`()
- Emits: `InputInvalid`
- To: `Idle`

### `SettleWrittenOutOfOrderReading`
- From: `Reading`
- On: `SettleWritten`()
- Emits: `InputInvalid`
- To: `Reading`

### `SettleWrittenOutOfOrderDeclaring`
- From: `Declaring`
- On: `SettleWritten`()
- Emits: `InputInvalid`
- To: `Declaring`

### `SettleWrittenOutOfOrderMarked`
- From: `Marked`
- On: `SettleWritten`()
- Emits: `InputInvalid`
- To: `Marked`

### `SettleWrittenOutOfOrderUnresolved`
- From: `Unresolved`
- On: `SettleWritten`()
- Emits: `InputInvalid`
- To: `Unresolved`

### `SettleNotSettled`
- From: `Settling`
- On: `SettleNotSettled`(end)
- Emits: `SettleEnded`
- To: `Idle`

### `SettleNotSettledOutOfOrderClosed`
- From: `Closed`
- On: `SettleNotSettled`(end)
- Emits: `InputInvalid`
- To: `Closed`

### `SettleNotSettledOutOfOrderCandidate`
- From: `Candidate`
- On: `SettleNotSettled`(end)
- Emits: `InputInvalid`
- To: `Candidate`

### `SettleNotSettledOutOfOrderRefused`
- From: `Refused`
- On: `SettleNotSettled`(end)
- Emits: `InputInvalid`
- To: `Refused`

### `SettleNotSettledOutOfOrderIdle`
- From: `Idle`
- On: `SettleNotSettled`(end)
- Emits: `InputInvalid`
- To: `Idle`

### `SettleNotSettledOutOfOrderReading`
- From: `Reading`
- On: `SettleNotSettled`(end)
- Emits: `InputInvalid`
- To: `Reading`

### `SettleNotSettledOutOfOrderDeclaring`
- From: `Declaring`
- On: `SettleNotSettled`(end)
- Emits: `InputInvalid`
- To: `Declaring`

### `SettleNotSettledOutOfOrderMarked`
- From: `Marked`
- On: `SettleNotSettled`(end)
- Emits: `InputInvalid`
- To: `Marked`

### `SettleNotSettledOutOfOrderUnresolved`
- From: `Unresolved`
- On: `SettleNotSettled`(end)
- Emits: `InputInvalid`
- To: `Unresolved`

### `MobLoadBeganIdle`
- From: `Idle`
- On: `MobLoadBegan`(mob)
- To: `Idle`

### `MobLoadBeganReading`
- From: `Reading`
- On: `MobLoadBegan`(mob)
- To: `Reading`

### `MobLoadBeganDeclaring`
- From: `Declaring`
- On: `MobLoadBegan`(mob)
- To: `Declaring`

### `MobLoadBeganMarked`
- From: `Marked`
- On: `MobLoadBegan`(mob)
- To: `Marked`

### `MobLoadBeganUnresolved`
- From: `Unresolved`
- On: `MobLoadBegan`(mob)
- To: `Unresolved`

### `MobLoadBeganSettling`
- From: `Settling`
- On: `MobLoadBegan`(mob)
- To: `Settling`

### `MobLoadBeganUnderACandidate`
- From: `Candidate`
- On: `MobLoadBegan`(mob)
- To: `Candidate`

### `MobLoadBeganOutOfOrderClosed`
- From: `Closed`
- On: `MobLoadBegan`(mob)
- Emits: `InputRefused`
- To: `Closed`

### `MobLoadBeganOutOfOrderRefused`
- From: `Refused`
- On: `MobLoadBegan`(mob)
- Emits: `InputRefused`
- To: `Refused`

### `MobLoadedIdle`
- From: `Idle`
- On: `MobLoaded`(mob)
- To: `Idle`

### `MobLoadedReading`
- From: `Reading`
- On: `MobLoaded`(mob)
- To: `Reading`

### `MobLoadedDeclaring`
- From: `Declaring`
- On: `MobLoaded`(mob)
- To: `Declaring`

### `MobLoadedMarked`
- From: `Marked`
- On: `MobLoaded`(mob)
- To: `Marked`

### `MobLoadedUnresolved`
- From: `Unresolved`
- On: `MobLoaded`(mob)
- To: `Unresolved`

### `MobLoadedSettling`
- From: `Settling`
- On: `MobLoaded`(mob)
- To: `Settling`

### `MobLoadedUnderACandidate`
- From: `Candidate`
- On: `MobLoaded`(mob)
- To: `Candidate`

### `MobLoadedOutOfOrderClosed`
- From: `Closed`
- On: `MobLoaded`(mob)
- Emits: `InputRefused`
- To: `Closed`

### `MobLoadedOutOfOrderRefused`
- From: `Refused`
- On: `MobLoaded`(mob)
- Emits: `InputRefused`
- To: `Refused`

### `ClassifyRowNotOpenClosed`
- From: `Closed`
- On: `ClassifyRow`(row)
- Emits: `InputRefused`
- To: `Closed`

### `ClassifyRowNotOpenRefused`
- From: `Refused`
- On: `ClassifyRow`(row)
- Emits: `InputRefused`
- To: `Refused`

### `ClassifyRowWhileReading`
- From: `Reading`
- On: `ClassifyRow`(row)
- Emits: `InputInvalid`
- To: `Reading`

### `ClassifyRowUnderNoTableCandidate`
- From: `Candidate`
- On: `ClassifyRow`(row)
- Emits: `RowNotInForce`
- To: `Candidate`

### `ClassifyRowNotDeclaredIdle`
- From: `Idle`
- On: `ClassifyRow`(row)
- Guards:
  - `not_declared_in_this_run`
- Emits: `RowNotInForce`
- To: `Idle`

### `ClassifyRowNotDeclaredDeclaring`
- From: `Declaring`
- On: `ClassifyRow`(row)
- Guards:
  - `not_declared_in_this_run`
- Emits: `RowNotInForce`
- To: `Declaring`

### `ClassifyRowNotDeclaredMarked`
- From: `Marked`
- On: `ClassifyRow`(row)
- Guards:
  - `not_declared_in_this_run`
- Emits: `RowNotInForce`
- To: `Marked`

### `ClassifyRowNotDeclaredUnresolved`
- From: `Unresolved`
- On: `ClassifyRow`(row)
- Guards:
  - `not_declared_in_this_run`
- Emits: `RowNotInForce`
- To: `Unresolved`

### `ClassifyRowNotDeclaredSettling`
- From: `Settling`
- On: `ClassifyRow`(row)
- Guards:
  - `not_declared_in_this_run`
- Emits: `RowNotInForce`
- To: `Settling`

### `ClassifyRowPendingIdle`
- From: `Idle`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `marked`
- Emits: `RowPending`
- To: `Idle`

### `ClassifyRowPendingDeclaring`
- From: `Declaring`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `marked`
- Emits: `RowPending`
- To: `Declaring`

### `ClassifyRowPendingMarked`
- From: `Marked`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `marked`
- Emits: `RowPending`
- To: `Marked`

### `ClassifyRowPendingUnresolved`
- From: `Unresolved`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `marked`
- Emits: `RowPending`
- To: `Unresolved`

### `ClassifyRowPendingSettling`
- From: `Settling`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `marked`
- Emits: `RowPending`
- To: `Settling`

### `ClassifyRowInForceIdle`
- From: `Idle`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `not_marked`
  - `in_force`
- Emits: `RowInForce`
- To: `Idle`

### `ClassifyRowInForceDeclaring`
- From: `Declaring`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `not_marked`
  - `in_force`
- Emits: `RowInForce`
- To: `Declaring`

### `ClassifyRowInForceMarked`
- From: `Marked`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `not_marked`
  - `in_force`
- Emits: `RowInForce`
- To: `Marked`

### `ClassifyRowInForceUnresolved`
- From: `Unresolved`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `not_marked`
  - `in_force`
- Emits: `RowInForce`
- To: `Unresolved`

### `ClassifyRowInForceSettling`
- From: `Settling`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `not_marked`
  - `in_force`
- Emits: `RowInForce`
- To: `Settling`

### `ClassifyRowNotInForceIdle`
- From: `Idle`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `not_marked`
  - `not_in_force`
- Emits: `RowNotInForce`
- To: `Idle`

### `ClassifyRowNotInForceDeclaring`
- From: `Declaring`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `not_marked`
  - `not_in_force`
- Emits: `RowNotInForce`
- To: `Declaring`

### `ClassifyRowNotInForceMarked`
- From: `Marked`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `not_marked`
  - `not_in_force`
- Emits: `RowNotInForce`
- To: `Marked`

### `ClassifyRowNotInForceUnresolved`
- From: `Unresolved`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `not_marked`
  - `not_in_force`
- Emits: `RowNotInForce`
- To: `Unresolved`

### `ClassifyRowNotInForceSettling`
- From: `Settling`
- On: `ClassifyRow`(row)
- Guards:
  - `declared_in_this_run`
  - `not_marked`
  - `not_in_force`
- Emits: `RowNotInForce`
- To: `Settling`

### `ClassifyUseNotOpenClosed`
- From: `Closed`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Emits: `InputRefused`
- To: `Closed`

### `ClassifyUseNotOpenRefused`
- From: `Refused`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Emits: `InputRefused`
- To: `Refused`

### `ClassifyUseWhileReading`
- From: `Reading`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Emits: `InputInvalid`
- To: `Reading`

### `ClassifyUseUnderNoTableCandidate`
- From: `Candidate`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Emits: `UseNotAdmitted`
- To: `Candidate`

### `ClassifyUseNotDeclaredIdle`
- From: `Idle`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `not_declared_in_this_run`
- Emits: `UseNotAdmitted`
- To: `Idle`

### `ClassifyUseNotDeclaredDeclaring`
- From: `Declaring`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `not_declared_in_this_run`
- Emits: `UseNotAdmitted`
- To: `Declaring`

### `ClassifyUseNotDeclaredMarked`
- From: `Marked`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `not_declared_in_this_run`
- Emits: `UseNotAdmitted`
- To: `Marked`

### `ClassifyUseNotDeclaredUnresolved`
- From: `Unresolved`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `not_declared_in_this_run`
- Emits: `UseNotAdmitted`
- To: `Unresolved`

### `ClassifyUseNotDeclaredSettling`
- From: `Settling`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `not_declared_in_this_run`
- Emits: `UseNotAdmitted`
- To: `Settling`

### `ClassifyUseOfNoRowInForceIdle`
- From: `Idle`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `not_the_pairs_row_in_force`
- Emits: `UseNotAdmitted`
- To: `Idle`

### `ClassifyUseOfNoRowInForceDeclaring`
- From: `Declaring`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `not_the_pairs_row_in_force`
- Emits: `UseNotAdmitted`
- To: `Declaring`

### `ClassifyUseOfNoRowInForceMarked`
- From: `Marked`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `not_the_pairs_row_in_force`
- Emits: `UseNotAdmitted`
- To: `Marked`

### `ClassifyUseOfNoRowInForceUnresolved`
- From: `Unresolved`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `not_the_pairs_row_in_force`
- Emits: `UseNotAdmitted`
- To: `Unresolved`

### `ClassifyUseOfNoRowInForceSettling`
- From: `Settling`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `not_the_pairs_row_in_force`
- Emits: `UseNotAdmitted`
- To: `Settling`

### `ClassifyUseNotAdmittedIdle`
- From: `Idle`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `not_admitted`
- Emits: `UseNotAdmitted`
- To: `Idle`

### `ClassifyUseNotAdmittedDeclaring`
- From: `Declaring`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `not_admitted`
- Emits: `UseNotAdmitted`
- To: `Declaring`

### `ClassifyUseNotAdmittedMarked`
- From: `Marked`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `not_admitted`
- Emits: `UseNotAdmitted`
- To: `Marked`

### `ClassifyUseNotAdmittedUnresolved`
- From: `Unresolved`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `not_admitted`
- Emits: `UseNotAdmitted`
- To: `Unresolved`

### `ClassifyUseNotAdmittedSettling`
- From: `Settling`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `not_admitted`
- Emits: `UseNotAdmitted`
- To: `Settling`

### `ClassifyUseUndecidedIdle`
- From: `Idle`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `admitted`
  - `marked`
- Emits: `UseUndecided`
- To: `Idle`

### `ClassifyUseUndecidedDeclaring`
- From: `Declaring`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `admitted`
  - `marked`
- Emits: `UseUndecided`
- To: `Declaring`

### `ClassifyUseUndecidedMarked`
- From: `Marked`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `admitted`
  - `marked`
- Emits: `UseUndecided`
- To: `Marked`

### `ClassifyUseUndecidedUnresolved`
- From: `Unresolved`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `admitted`
  - `marked`
- Emits: `UseUndecided`
- To: `Unresolved`

### `ClassifyUseUndecidedSettling`
- From: `Settling`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `admitted`
  - `marked`
- Emits: `UseUndecided`
- To: `Settling`

### `ClassifyUseAdmittedIdle`
- From: `Idle`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `admitted`
  - `not_marked`
- Emits: `UseAdmitted`
- To: `Idle`

### `ClassifyUseAdmittedDeclaring`
- From: `Declaring`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `admitted`
  - `not_marked`
- Emits: `UseAdmitted`
- To: `Declaring`

### `ClassifyUseAdmittedMarked`
- From: `Marked`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `admitted`
  - `not_marked`
- Emits: `UseAdmitted`
- To: `Marked`

### `ClassifyUseAdmittedUnresolved`
- From: `Unresolved`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `admitted`
  - `not_marked`
- Emits: `UseAdmitted`
- To: `Unresolved`

### `ClassifyUseAdmittedSettling`
- From: `Settling`
- On: `ClassifyUse`(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
- Guards:
  - `declared_in_this_run`
  - `the_pairs_row_in_force`
  - `admitted`
  - `not_marked`
- Emits: `UseAdmitted`
- To: `Settling`

### `ClassifyOfferNotOpenClosed`
- From: `Closed`
- On: `ClassifyOffer`(mob, name, member_ref)
- Emits: `InputRefused`
- To: `Closed`

### `ClassifyOfferNotOpenRefused`
- From: `Refused`
- On: `ClassifyOffer`(mob, name, member_ref)
- Emits: `InputRefused`
- To: `Refused`

### `ClassifyOfferWhileReading`
- From: `Reading`
- On: `ClassifyOffer`(mob, name, member_ref)
- Emits: `InputInvalid`
- To: `Reading`

### `ClassifyOfferUnderNoTableCandidate`
- From: `Candidate`
- On: `ClassifyOffer`(mob, name, member_ref)
- Emits: `OfferNotApplied`
- To: `Candidate`

### `ClassifyOfferOverNoTableIdle`
- From: `Idle`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `no_table`
- Emits: `OfferNotApplied`
- To: `Idle`

### `ClassifyOfferOverNoTableDeclaring`
- From: `Declaring`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `no_table`
- Emits: `OfferNotApplied`
- To: `Declaring`

### `ClassifyOfferOverNoTableMarked`
- From: `Marked`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `no_table`
- Emits: `OfferNotApplied`
- To: `Marked`

### `ClassifyOfferOverNoTableUnresolved`
- From: `Unresolved`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `no_table`
- Emits: `OfferNotApplied`
- To: `Unresolved`

### `ClassifyOfferOverNoTableSettling`
- From: `Settling`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `no_table`
- Emits: `OfferNotApplied`
- To: `Settling`

### `ClassifyOfferNotKnownIdle`
- From: `Idle`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `a_new_acceptor_in_the_mob_is_being_written`
- Emits: `OfferNotKnown`
- To: `Idle`

### `ClassifyOfferNotKnownDeclaring`
- From: `Declaring`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `a_new_acceptor_in_the_mob_is_being_written`
- Emits: `OfferNotKnown`
- To: `Declaring`

### `ClassifyOfferNotKnownMarked`
- From: `Marked`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `a_new_acceptor_in_the_mob_is_being_written`
- Emits: `OfferNotKnown`
- To: `Marked`

### `ClassifyOfferNotKnownUnresolved`
- From: `Unresolved`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `a_new_acceptor_in_the_mob_is_being_written`
- Emits: `OfferNotKnown`
- To: `Unresolved`

### `ClassifyOfferNotKnownSettling`
- From: `Settling`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `a_new_acceptor_in_the_mob_is_being_written`
- Emits: `OfferNotKnown`
- To: `Settling`

### `ClassifyOfferMayBeNamedIdle`
- From: `Idle`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `newly_named`
- Emits: `OfferNotKnown`
- To: `Idle`

### `ClassifyOfferMayBeNamedDeclaring`
- From: `Declaring`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `newly_named`
- Emits: `OfferNotKnown`
- To: `Declaring`

### `ClassifyOfferMayBeNamedMarked`
- From: `Marked`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `newly_named`
- Emits: `OfferNotKnown`
- To: `Marked`

### `ClassifyOfferMayBeNamedUnresolved`
- From: `Unresolved`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `newly_named`
- Emits: `OfferNotKnown`
- To: `Unresolved`

### `ClassifyOfferMayBeNamedSettling`
- From: `Settling`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `newly_named`
- Emits: `OfferNotKnown`
- To: `Settling`

### `ClassifyOfferNotDeclaredIdle`
- From: `Idle`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `no_row_names_it`
- Emits: `OfferNotDeclared`
- To: `Idle`

### `ClassifyOfferNotDeclaredDeclaring`
- From: `Declaring`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `no_row_names_it`
- Emits: `OfferNotDeclared`
- To: `Declaring`

### `ClassifyOfferNotDeclaredMarked`
- From: `Marked`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `no_row_names_it`
- Emits: `OfferNotDeclared`
- To: `Marked`

### `ClassifyOfferNotDeclaredUnresolved`
- From: `Unresolved`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `no_row_names_it`
- Emits: `OfferNotDeclared`
- To: `Unresolved`

### `ClassifyOfferNotDeclaredSettling`
- From: `Settling`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `no_row_names_it`
- Emits: `OfferNotDeclared`
- To: `Settling`

### `ClassifyOfferAppliedIdle`
- From: `Idle`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `pinned_in_this_load`
  - `declared_in_this_run`
- Emits: `OfferAppliedInThisLoad`
- To: `Idle`

### `ClassifyOfferAppliedDeclaring`
- From: `Declaring`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `pinned_in_this_load`
  - `declared_in_this_run`
- Emits: `OfferAppliedInThisLoad`
- To: `Declaring`

### `ClassifyOfferAppliedMarked`
- From: `Marked`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `pinned_in_this_load`
  - `declared_in_this_run`
- Emits: `OfferAppliedInThisLoad`
- To: `Marked`

### `ClassifyOfferAppliedUnresolved`
- From: `Unresolved`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `pinned_in_this_load`
  - `declared_in_this_run`
- Emits: `OfferAppliedInThisLoad`
- To: `Unresolved`

### `ClassifyOfferAppliedSettling`
- From: `Settling`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `pinned_in_this_load`
  - `declared_in_this_run`
- Emits: `OfferAppliedInThisLoad`
- To: `Settling`

### `ClassifyOfferPinnedUnderAnotherTableIdle`
- From: `Idle`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `pinned_in_this_load`
  - `not_declared_in_this_run`
- Emits: `OfferNotKnown`
- To: `Idle`

### `ClassifyOfferPinnedUnderAnotherTableDeclaring`
- From: `Declaring`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `pinned_in_this_load`
  - `not_declared_in_this_run`
- Emits: `OfferNotKnown`
- To: `Declaring`

### `ClassifyOfferPinnedUnderAnotherTableMarked`
- From: `Marked`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `pinned_in_this_load`
  - `not_declared_in_this_run`
- Emits: `OfferNotKnown`
- To: `Marked`

### `ClassifyOfferPinnedUnderAnotherTableUnresolved`
- From: `Unresolved`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `pinned_in_this_load`
  - `not_declared_in_this_run`
- Emits: `OfferNotKnown`
- To: `Unresolved`

### `ClassifyOfferPinnedUnderAnotherTableSettling`
- From: `Settling`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `pinned_in_this_load`
  - `not_declared_in_this_run`
- Emits: `OfferNotKnown`
- To: `Settling`

### `ClassifyOfferNotAppliedIdle`
- From: `Idle`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `not_pinned_in_this_load`
- Emits: `OfferNotApplied`
- To: `Idle`

### `ClassifyOfferNotAppliedDeclaring`
- From: `Declaring`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `not_pinned_in_this_load`
- Emits: `OfferNotApplied`
- To: `Declaring`

### `ClassifyOfferNotAppliedMarked`
- From: `Marked`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `not_pinned_in_this_load`
- Emits: `OfferNotApplied`
- To: `Marked`

### `ClassifyOfferNotAppliedUnresolved`
- From: `Unresolved`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `not_pinned_in_this_load`
- Emits: `OfferNotApplied`
- To: `Unresolved`

### `ClassifyOfferNotAppliedSettling`
- From: `Settling`
- On: `ClassifyOffer`(mob, name, member_ref)
- Guards:
  - `a_table`
  - `no_write_in_the_mob`
  - `not_newly_named`
  - `a_row_names_it`
  - `not_pinned_in_this_load`
- Emits: `OfferNotApplied`
- To: `Settling`

### `ClassifySeverNotOpenClosed`
- From: `Closed`
- On: `ClassifySever`(row, pair, generation)
- Emits: `InputRefused`
- To: `Closed`

### `ClassifySeverNotOpenRefused`
- From: `Refused`
- On: `ClassifySever`(row, pair, generation)
- Emits: `InputRefused`
- To: `Refused`

### `ClassifySeverWhileReading`
- From: `Reading`
- On: `ClassifySever`(row, pair, generation)
- Emits: `InputInvalid`
- To: `Reading`

### `ClassifyChangeNotOpenClosed`
- From: `Closed`
- On: `ClassifyChange`(another_gateways_row)
- Emits: `InputRefused`
- To: `Closed`

### `ClassifyChangeNotOpenRefused`
- From: `Refused`
- On: `ClassifyChange`(another_gateways_row)
- Emits: `InputRefused`
- To: `Refused`

### `ClassifyChangeOutOfOrderReading`
- From: `Reading`
- On: `ClassifyChange`(another_gateways_row)
- Emits: `InputInvalid`
- To: `Reading`

### `ClassifyChangeOutOfOrderDeclaring`
- From: `Declaring`
- On: `ClassifyChange`(another_gateways_row)
- Emits: `InputInvalid`
- To: `Declaring`

### `ClassifyChangeOutOfOrderMarked`
- From: `Marked`
- On: `ClassifyChange`(another_gateways_row)
- Emits: `InputInvalid`
- To: `Marked`

### `ClassifyChangeOutOfOrderSettling`
- From: `Settling`
- On: `ClassifyChange`(another_gateways_row)
- Emits: `InputInvalid`
- To: `Settling`

### `ClassifyChangeRouteNotServedCandidate`
- From: `Candidate`
- On: `ClassifyChange`(another_gateways_row)
- Guards:
  - `a_row_of_another_gateway`
- Emits: `InputRefused`
- To: `Candidate`

### `ClassifyChangeRouteNotServedIdle`
- From: `Idle`
- On: `ClassifyChange`(another_gateways_row)
- Guards:
  - `a_row_of_another_gateway`
- Emits: `InputRefused`
- To: `Idle`

### `ClassifyChangeRouteNotServedUnresolved`
- From: `Unresolved`
- On: `ClassifyChange`(another_gateways_row)
- Guards:
  - `a_row_of_another_gateway`
- Emits: `InputRefused`
- To: `Unresolved`

### `ClassifyChangeByACandidate`
- From: `Candidate`
- On: `ClassifyChange`(another_gateways_row)
- Guards:
  - `rows_of_this_host`
- Emits: `InputRefused`
- To: `Candidate`

### `ClassifyChangeRecordsKeepNothingIdle`
- From: `Idle`
- On: `ClassifyChange`(another_gateways_row)
- Guards:
  - `rows_of_this_host`
  - `records_keep_nothing`
- Emits: `InputRefused`
- To: `Idle`

### `ClassifyChangeRecordsKeepNothingUnresolved`
- From: `Unresolved`
- On: `ClassifyChange`(another_gateways_row)
- Guards:
  - `rows_of_this_host`
  - `records_keep_nothing`
- Emits: `InputRefused`
- To: `Unresolved`

### `ClassifyChangeMayBeginIdle`
- From: `Idle`
- On: `ClassifyChange`(another_gateways_row)
- Guards:
  - `rows_of_this_host`
  - `records_keep_the_change`
- Emits: `ChangeMayBegin`
- To: `Idle`

### `ClassifyChangeMayBeginUnresolved`
- From: `Unresolved`
- On: `ClassifyChange`(another_gateways_row)
- Guards:
  - `rows_of_this_host`
  - `records_keep_the_change`
- Emits: `ChangeMayBegin`
- To: `Unresolved`

### `ClassifySeverUnderNoTableCandidate`
- From: `Candidate`
- On: `ClassifySever`(row, pair, generation)
- Emits: `SeverMustNotBeAsked`
- To: `Candidate`

### `ClassifySeverMayBeAskedIdle`
- From: `Idle`
- On: `ClassifySever`(row, pair, generation)
- Guards:
  - `a_table`
  - `not_in_force`
  - `withdrawn_or_settled`
- Emits: `SeverMayBeAsked`
- To: `Idle`

### `ClassifySeverMayBeAskedDeclaring`
- From: `Declaring`
- On: `ClassifySever`(row, pair, generation)
- Guards:
  - `a_table`
  - `not_in_force`
  - `withdrawn_or_settled`
- Emits: `SeverMayBeAsked`
- To: `Declaring`

### `ClassifySeverMayBeAskedMarked`
- From: `Marked`
- On: `ClassifySever`(row, pair, generation)
- Guards:
  - `a_table`
  - `not_in_force`
  - `withdrawn_or_settled`
- Emits: `SeverMayBeAsked`
- To: `Marked`

### `ClassifySeverMayBeAskedUnresolved`
- From: `Unresolved`
- On: `ClassifySever`(row, pair, generation)
- Guards:
  - `a_table`
  - `not_in_force`
  - `withdrawn_or_settled`
- Emits: `SeverMayBeAsked`
- To: `Unresolved`

### `ClassifySeverMayBeAskedSettling`
- From: `Settling`
- On: `ClassifySever`(row, pair, generation)
- Guards:
  - `a_table`
  - `not_in_force`
  - `withdrawn_or_settled`
- Emits: `SeverMayBeAsked`
- To: `Settling`

### `ClassifySeverMustNotBeAskedIdle`
- From: `Idle`
- On: `ClassifySever`(row, pair, generation)
- Guards:
  - `no_table_or_no_such_row`
- Emits: `SeverMustNotBeAsked`
- To: `Idle`

### `ClassifySeverMustNotBeAskedDeclaring`
- From: `Declaring`
- On: `ClassifySever`(row, pair, generation)
- Guards:
  - `no_table_or_no_such_row`
- Emits: `SeverMustNotBeAsked`
- To: `Declaring`

### `ClassifySeverMustNotBeAskedMarked`
- From: `Marked`
- On: `ClassifySever`(row, pair, generation)
- Guards:
  - `no_table_or_no_such_row`
- Emits: `SeverMustNotBeAsked`
- To: `Marked`

### `ClassifySeverMustNotBeAskedUnresolved`
- From: `Unresolved`
- On: `ClassifySever`(row, pair, generation)
- Guards:
  - `no_table_or_no_such_row`
- Emits: `SeverMustNotBeAsked`
- To: `Unresolved`

### `ClassifySeverMustNotBeAskedSettling`
- From: `Settling`
- On: `ClassifySever`(row, pair, generation)
- Guards:
  - `no_table_or_no_such_row`
- Emits: `SeverMustNotBeAsked`
- To: `Settling`

### `ClassifyTableNotOpenClosed`
- From: `Closed`
- On: `ClassifyTable`()
- Emits: `InputRefused`
- To: `Closed`

### `ClassifyTableNotOpenRefused`
- From: `Refused`
- On: `ClassifyTable`()
- Emits: `InputRefused`
- To: `Refused`

### `ClassifyTableWhileReading`
- From: `Reading`
- On: `ClassifyTable`()
- Emits: `InputInvalid`
- To: `Reading`

### `ClassifyTableUnderNoTableCandidate`
- From: `Candidate`
- On: `ClassifyTable`()
- Emits: `TableNotDeclared`
- To: `Candidate`

### `ClassifyTableNotDeclaredIdle`
- From: `Idle`
- On: `ClassifyTable`()
- Guards:
  - `not_declared_in_this_run`
- Emits: `TableNotDeclared`
- To: `Idle`

### `ClassifyTableNotDeclaredDeclaring`
- From: `Declaring`
- On: `ClassifyTable`()
- Guards:
  - `not_declared_in_this_run`
- Emits: `TableNotDeclared`
- To: `Declaring`

### `ClassifyTableNotDeclaredMarked`
- From: `Marked`
- On: `ClassifyTable`()
- Guards:
  - `not_declared_in_this_run`
- Emits: `TableNotDeclared`
- To: `Marked`

### `ClassifyTableNotDeclaredUnresolved`
- From: `Unresolved`
- On: `ClassifyTable`()
- Guards:
  - `not_declared_in_this_run`
- Emits: `TableNotDeclared`
- To: `Unresolved`

### `ClassifyTableNotDeclaredSettling`
- From: `Settling`
- On: `ClassifyTable`()
- Guards:
  - `not_declared_in_this_run`
- Emits: `TableNotDeclared`
- To: `Settling`

### `ClassifyTableDeclaredIdle`
- From: `Idle`
- On: `ClassifyTable`()
- Guards:
  - `declared_in_this_run`
- Emits: `TableDeclared`
- To: `Idle`

### `ClassifyTableDeclaredDeclaring`
- From: `Declaring`
- On: `ClassifyTable`()
- Guards:
  - `declared_in_this_run`
- Emits: `TableDeclared`
- To: `Declaring`

### `ClassifyTableDeclaredMarked`
- From: `Marked`
- On: `ClassifyTable`()
- Guards:
  - `declared_in_this_run`
- Emits: `TableDeclared`
- To: `Marked`

### `ClassifyTableDeclaredUnresolved`
- From: `Unresolved`
- On: `ClassifyTable`()
- Guards:
  - `declared_in_this_run`
- Emits: `TableDeclared`
- To: `Unresolved`

### `ClassifyTableDeclaredSettling`
- From: `Settling`
- On: `ClassifyTable`()
- Guards:
  - `declared_in_this_run`
- Emits: `TableDeclared`
- To: `Settling`

### `ClassifyLaunchNotOpenClosed`
- From: `Closed`
- On: `ClassifyLaunch`()
- Emits: `InputRefused`
- To: `Closed`

### `ClassifyLaunchNotOpenRefused`
- From: `Refused`
- On: `ClassifyLaunch`()
- Emits: `InputRefused`
- To: `Refused`

### `ClassifyLaunchWhileReading`
- From: `Reading`
- On: `ClassifyLaunch`()
- Emits: `InputInvalid`
- To: `Reading`

### `ClassifyLaunchUnderNoTableCandidate`
- From: `Candidate`
- On: `ClassifyLaunch`()
- Emits: `LaunchDeclarationDoesNotStand`
- To: `Candidate`

### `ClassifyLaunchDoesNotStandIdle`
- From: `Idle`
- On: `ClassifyLaunch`()
- Guards:
  - `does_not_stand`
- Emits: `LaunchDeclarationDoesNotStand`
- To: `Idle`

### `ClassifyLaunchDoesNotStandDeclaring`
- From: `Declaring`
- On: `ClassifyLaunch`()
- Guards:
  - `does_not_stand`
- Emits: `LaunchDeclarationDoesNotStand`
- To: `Declaring`

### `ClassifyLaunchDoesNotStandMarked`
- From: `Marked`
- On: `ClassifyLaunch`()
- Guards:
  - `does_not_stand`
- Emits: `LaunchDeclarationDoesNotStand`
- To: `Marked`

### `ClassifyLaunchDoesNotStandUnresolved`
- From: `Unresolved`
- On: `ClassifyLaunch`()
- Guards:
  - `does_not_stand`
- Emits: `LaunchDeclarationDoesNotStand`
- To: `Unresolved`

### `ClassifyLaunchDoesNotStandSettling`
- From: `Settling`
- On: `ClassifyLaunch`()
- Guards:
  - `does_not_stand`
- Emits: `LaunchDeclarationDoesNotStand`
- To: `Settling`

### `ClassifyLaunchStandsIdle`
- From: `Idle`
- On: `ClassifyLaunch`()
- Guards:
  - `stands`
- Emits: `LaunchDeclarationStands`
- To: `Idle`

### `ClassifyLaunchStandsDeclaring`
- From: `Declaring`
- On: `ClassifyLaunch`()
- Guards:
  - `stands`
- Emits: `LaunchDeclarationStands`
- To: `Declaring`

### `ClassifyLaunchStandsMarked`
- From: `Marked`
- On: `ClassifyLaunch`()
- Guards:
  - `stands`
- Emits: `LaunchDeclarationStands`
- To: `Marked`

### `ClassifyLaunchStandsUnresolved`
- From: `Unresolved`
- On: `ClassifyLaunch`()
- Guards:
  - `stands`
- Emits: `LaunchDeclarationStands`
- To: `Unresolved`

### `ClassifyLaunchStandsSettling`
- From: `Settling`
- On: `ClassifyLaunch`()
- Guards:
  - `stands`
- Emits: `LaunchDeclarationStands`
- To: `Settling`

## Coverage
### Code Anchors
- `work_exchange_lifecycle` (machine `WorkExchangeLifecycleMachine`): `crates/meerkat-workgraph/src/machines/work_exchange_lifecycle.rs` — WorkExchangeLifecycleMachine owns the applied work order exchange declaration of one host realm: the table of rows as the record holds it (which rows are in force and at which generation, which are withdrawn and since which revision, and for each pair id the highest generation of it that was settled); the step from one declaration to the next (a row kept, withdrawn or started as a new generation, a rollback refused, the applied revision with other content a conflict, a new row refused over too many withdrawn rows); the phases of an apply from its mark to the three ends of its record's write, with the swap of the table and the replacement of every seat mark in one transition; what became of the declaration the launch carried, a launch that speaks for no composition and a refused launch included; the seat marks an apply made and their forgetting at every load of a member's mob; which use a row admits, in a run that declared the table and between two mobs of this host; the settle of a withdrawn row no graph holds an open half of, which raises its pair's settled generation; and whether the host may ask to end an open half (of a row withdrawn in the table, or of a generation at or below its pair's settled one, never of a row in force). Every input carries what the shell read as raw facts, rows, members and seats are references the machine compares and never reads, and an input out of its order is no input of the lifecycle

### Scenarios
- `work_exchange_open` — work_exchange_lifecycle_machine.rs::the_run_is_opened_once opens a run that speaks and one that speaks for no composition with what the open states, and answers a second open as no input in whatever phase
- `work_exchange_record_read` — work_exchange_lifecycle_machine.rs::a_read_exchanges_the_whole_table_for_the_record hands in a record's rows in force, withdrawn and settled and takes them as the table at the record's revision, begins the next read with no table and takes a record with no document as a table at revision 0, and answers each input of a read out of its order as no input
- `work_exchange_unreadable_record` — work_exchange_lifecycle_machine.rs::a_record_that_is_no_table_is_held_unreadable_and_puts_no_row_in_force holds a record unreadable where its document is not read, two rows are in force for one pair id, a reference stands twice, a row is withdrawn at or before its generation or has none, a row stands at its pair's settled generation, a pair id has two settled entries, a settled entry has no generation, or a generation, a withdrawal or a settled entry is later than the revision; then no row, no settled entry and no mark stands, nothing is applied or settled over it, no row is in force, no offer is applied and the host may not ask to end a half
- `work_exchange_candidate_launch` — work_exchange_lifecycle_machine.rs::a_launch_that_speaks_for_no_composition_reads_once_and_changes_nothing lets a launch that speaks for no composition read the record once, refuses its second read, its apply, its settle and its change, lists the row it read as not in force and admitting nothing, forgets nothing at a load, takes its declaration once as not applied (over a table and over a record that is no table), and refuses a launch whose declaration holds a row of another gateway
- `work_exchange_apply_refusals` — work_exchange_lifecycle_machine.rs::an_apply_is_refused_in_the_order_of_its_checks refuses an apply whose declaration holds a row of another gateway before anything is read, answers one before the record is read as no input, then refuses records that keep nothing, a declaration with no revision (as no input) and a lower revision as a rollback, and begins a declaration in an idle run only
- `work_exchange_declaration_step` — work_exchange_lifecycle_machine.rs::a_declaration_steps_the_table_by_each_rows_authority withdraws every row in force a declaration does not keep, keeps a row declared with the same authority at its generation, starts a new generation at the declaration's revision for another authority of a pair and for a new pair, names a new acceptor only where no row in force names it, answers a pair declared twice and a wrong row reference as no input, judges without changing anything, leaves the table as read when the declaration is given up, and marks a kept row whose content changed
- `work_exchange_applied_revision` — work_exchange_lifecycle_machine.rs::the_applied_revision_is_the_same_declaration_or_a_conflict judges a declaration at the applied revision as a conflict where it has fewer rows, another row, another authority or other content, stages nothing for it and neither pins nor marks it; judges the same rows as unchanged, writes nothing and replaces every mark by the seats the apply read, keeping a seat only for a member a row names whose mob has the same load number, stated at the read and at the pin
- `work_exchange_apply_written` — work_exchange_lifecycle_machine.rs::an_apply_marks_its_rows_before_the_write_and_swaps_when_it_is_written marks the rows an apply removes and the member it newly names before its record is written, answers a marked row as pending, a kept row as in force and a staged row as not in force, answers every name of the newly named member's mob as not known, and at a write known to have written swaps the table at the new revision and replaces every mark in the one transition
- `work_exchange_write_ends` — work_exchange_lifecycle_machine.rs::a_write_known_not_to_have_written_clears_the_apply_and_one_of_no_known_outcome_keeps_its_marks leaves the run as it was before the apply at a write known not to have written; at a write of no known outcome keeps the marked row pending and the newly named member not known, ends the whole mob's not known, begins no change over it, and clears what the apply marked at the next read of the record, whose table at the written revision this run did not declare
- `work_exchange_withdrawn_limit` — work_exchange_lifecycle_machine.rs::a_new_row_is_refused_over_too_many_withdrawn_rows_and_a_removal_never_is judges a declaration that puts a new row in force over more withdrawn rows than the limit as too many withdrawn and never marks it, takes the same step within the limit, and never refuses a declaration that puts no row in force: every row in force is withdrawn at its revision
- `work_exchange_launch_standings` — work_exchange_lifecycle_machine.rs::the_declaration_a_launch_carried_gets_one_standing answers the launch's declaration before the record is read and without a revision as no input, takes it once, and gives it its standing without a write: older than the applied one, not applied over a record that is no table, the same as the applied one (this run then declared the table and its rows are in force), in conflict with the applied one, or too many withdrawn; a launch's declaration is not given up, and an apply's mark and pin are no inputs for it
- `work_exchange_launch_write` — work_exchange_lifecycle_machine.rs::a_launch_applies_a_newer_declaration_by_its_record_or_is_refused asks for the record's write for a launch's newer declaration and marks the member it newly names before that write, so that every name of that member's mob is not known while it is under way; applies it when the write is known to have written, with what it marked cleared, no seat pinned and the launch's declaration standing as the applied one; refuses the launch, with no way out, where the declaration was not recorded, was recorded with no known outcome, or holds a row of another gateway
- `work_exchange_settle` — work_exchange_lifecycle_machine.rs::a_withdrawn_row_is_settled_only_where_no_graph_holds_an_open_half answers a settle before the record is read as no input, refuses it where the records keep nothing, for a row that is not withdrawn and where either graph holds an open half; settles nothing where the write did not answer written; and at a write known to have written takes the row out of the table, keeps its generation as its pair's settled entry and keeps a mark only for a member another row names. The host may ask to end a half of a withdrawn or settled row only
- `work_exchange_load` — work_exchange_lifecycle_machine.rs::a_load_of_a_mob_forgets_every_mark_of_its_members forgets every mark of a member of a mob when a load of it begins and when it is loaded, in an idle run and inside an apply's write alike, leaves the marks of other mobs, and refuses a load in a run that is not opened
- `work_exchange_use` — work_exchange_lifecycle_machine.rs::a_row_admits_a_use_only_in_a_run_that_declared_the_table admits no use of a row this run did not declare; in a run that declared the table admits a member's own offer only by a member the row names, to its acceptor and from exactly the seat an apply marked, admits what the host carries back, carries in and what the acceptor holds without a mark, admits only the pair's row in force at its generation, answers a use of a row an apply marked as not decided, and admits nothing under a row between a mob and itself
- `work_exchange_offer` — work_exchange_lifecycle_machine.rs::an_offer_is_answered_from_the_mark_of_an_apply_in_this_load answers an offer to a member as not applied before the record is read, as not declared where no row in force names the member as its acceptor, as not applied where a row in force names it and no apply pinned its seat, and as applied at the seat an apply pinned; a mark under the reference of another member is no mark of the asked one
- `work_exchange_declared_revision` — work_exchange_lifecycle_machine.rs::a_table_read_at_another_revision_is_not_the_one_this_run_declared answers the table as declared by this run only at the revision an apply answered at: a table read later at another revision is not declared, puts no row in force and admits no use, until an apply answers at that revision; an offer to a member whose seat is pinned is then not known, never applied, until that apply answers, while a member no row names stays not declared; the launch's declaration holds its revision the same way
- `work_exchange_launch_marks` — work_exchange_lifecycle_machine.rs::the_launch_marks_its_rows_and_its_newly_named_members_as_an_apply_does marks the row a launch's newer declaration withdraws and the member it newly names before its record is written, as an apply does: in a run that declared the table the marked row is pending, a use under it is not decided and every name of the newly named member's mob is not known during the write; at a write known to have written swaps the table, clears what the launch marked, pins no seat and leaves the marks an apply left
- `work_exchange_withdrawn_names_nobody` — work_exchange_lifecycle_machine.rs::a_withdrawn_row_names_nobody_for_a_new_offer answers an offer to a member only a withdrawn row names as not declared, though the mark of that member is kept; a declaration that names the member again under a new pair id names it newly: not known during the write, and still not known after a write of no known outcome
- `work_exchange_pinned_row` — work_exchange_lifecycle_machine.rs::an_offer_is_applied_only_by_a_row_that_stood_at_the_pin answers an offer as applied only where a row in force that stood at the latest pin names the member: a mark kept for a member a withdrawn row names does not apply a row put in force later, whether the launch's declaration put it in force after an apply withdrew the member's row or a write of no known outcome had written it and the record was read back; the member is declared and not applied until an apply pins at the row's revision; a member a row that stood at the pin names is applied as before under the launch's declaration, and not known under the table read back, which this run did not declare
- `work_exchange_pinned_row_offers` — work_exchange_lifecycle_machine.rs::a_members_own_offer_is_admitted_only_under_a_row_that_stood_at_the_pin admits a member's own offer only under a row in force that stood at the latest pin: under a row the launch's declaration put in force after an apply, the mark that apply left admits no offer, while the host's own carrying is admitted and the rows that stood at the pin admit as before, until an apply pins at the row's revision; a run whose table only the launch declared answers the same; and under a table a write of no known outcome left and this run did not declare, no use is admitted until the apply made again pins
- `work_exchange_unresolved_offer` — work_exchange_lifecycle_machine.rs::an_offer_to_a_member_a_lost_write_newly_names_is_not_known_until_the_record_is_read_again answers an offer to a member that a write of no known outcome newly names as not known while the machine stands unresolved, and every other name as it stands; after the record is read again answers that member as not declared where the write had not written and as declared and not applied where it had, until the apply made again pins its seat, and a member whose seat is pinned as not known under the table read back until that apply answers; a member a row in force names is never answered as not declared
- `work_exchange_launch_stands` — work_exchange_lifecycle_machine.rs::whether_the_launchs_declaration_stands_as_the_applied_one_is_the_machines_answer answers whether the launch's declaration stands as the applied one: not for a run that is not opened, never for a launch that speaks for no composition, not where the launch carried none or got another standing, not before the launch's write is known to have written; it stands once the launch applied it or carried the applied one, until an apply at run time swaps the table to another revision, a later read finds the table at another revision or the record is no table; a question that meets a read is no input
- `work_exchange_change` — work_exchange_lifecycle_machine.rs::whether_a_change_may_begin_is_asked_before_the_record_is_read refuses the question in a run that is not opened, refuses a change whose declaration holds a row of another gateway first and then one where the records keep nothing, lets a change begin otherwise, and answers the question as out of its order while a read or a write is under way
- `work_exchange_questions_out_of_place` — work_exchange_lifecycle_machine.rs::a_question_that_meets_a_read_is_a_fault_and_one_to_a_run_not_opened_is_refused answers every question that meets a read under way as no input of the lifecycle, never as nothing in force, and refuses every question to a run that is not opened
- `work_exchange_sever_at_or_below` — work_exchange_lifecycle_machine.rs::the_sever_is_asked_at_or_below_the_highest_settled_generation_of_its_pair answers the sever's question by the pair's one settled entry: the host may ask to end a half at that generation and at every generation below it, though the record keeps no entry of the lower ones, and for a row withdrawn in the table above it; it may not ask above the entry for a row the table does not hold, for a row in force whatever its pair's entry says, for no generation, or for a pair with no entry
- `work_exchange_settled_entry` — work_exchange_lifecycle_machine.rs::a_pair_keeps_one_settled_entry_which_a_settle_raises_and_never_lowers keeps one settled entry for a pair id, the highest generation of it that was settled: the first settle of a pair makes its entry, a settle of a higher generation raises it, and a settle of a lower generation leaves it where it is; the settled row leaves the table each time, and the sever's question follows the raised entry
- `work_exchange_totality` — work_exchange_lifecycle_machine.rs::every_phase_answers_every_input gives every input to a machine in each of the nine phases: each has an arm, answers at most once, and an input that is refused or is no input of the lifecycle changes nothing
