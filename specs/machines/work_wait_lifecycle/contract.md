# WorkWaitLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::work_wait_lifecycle`

## State
- Phase enum: `Waiting | Satisfied | TimedOut | ItemClosed`
- `revision`: `u64`
- `deadline_utc_ms`: `Option<u64>`
- `ended_at_utc_ms`: `Option<u64>`
- `waiter_wake`: `Option<WorkWaitWakeCause>`
- `waiter_wake_delivered`: `Bool`
- `owner_wake`: `Option<WorkWaitWakeCause>`
- `owner_wake_delivered`: `Bool`
- `waiter_wake_undeliverable`: `Bool`
- `owner_wake_undeliverable`: `Bool`
- `waiter_wake_owner_not_found`: `Bool`
- `owner_wake_owner_not_found`: `Bool`
- `evidence_baseline`: `Option<u64>`
- `judged_over_entries`: `Bool`

## Inputs
- `Open`(deadline_utc_ms: u64, evidence_baseline: Option<u64>, over_entries: Bool)
- `ObserveDeadline`(observed_at_utc_ms: u64, owner_holds_item: Bool)
- `ObserveConditionMet`(at_utc_ms: u64)
- `RecordWakeDelivered`(recipient: WorkWaitWakeRecipient)
- `RecordWakeUndeliverable`(recipient: WorkWaitWakeRecipient)
- `RecordWakeOwnerNotFound`(recipient: WorkWaitWakeRecipient, observed_at_utc_ms: u64)
- `RecordWakeNeverDeliveredHere`(recipient: WorkWaitWakeRecipient, observed_at_utc_ms: u64)
- `ObserveEvidenceCount`(evidence_count: u64, at_utc_ms: u64)
- `ObserveItemClosed`(at_utc_ms: u64)
- `ClassifyWakeObservation`(evidence: WorkWaitWakeEvidence, fresh: Bool)
- `ClassifyWakeAge`(deadline_ms: u64, observed_at_utc_ms: u64)
- `DecideWake`(recipient: WorkWaitWakeRecipient, form: WorkWaitWakeForm, standing: WorkWaitWakeStanding, access: WorkWaitWakeAccess, fresh: Bool, mandate: Bool, aged: Bool)
- `PermitWaitTimerRetirement`

## Signals

## Effects
- `WaitOpened`(deadline_utc_ms: u64)
- `WaitDeadlineObserved`(verdict: WorkWaitDeadlineVerdict)
- `WaitConditionObserved`(verdict: WorkWaitConditionVerdict)
- `WaiterWakeOwed`(reason: WorkWaitWakeCause)
- `OwnerWakeOwed`(reason: WorkWaitWakeCause)
- `WakeDeliveryObserved`(verdict: WorkWaitWakeDeliveryVerdict)
- `WaitEvidenceObserved`(verdict: WorkWaitEvidenceVerdict)
- `WakeObservationClassified`(report: WorkWaitWakeReport, retry: Bool, carrier_at_age: Bool)
- `WakeAgeClassified`(reached: Bool)
- `WakeDecided`(action: WorkWaitWakeAction)

## Invariants
- `waiting_has_no_end`
- `ended_wait_records_its_end`
- `timeout_never_precedes_its_deadline`
- `owner_wake_only_at_timeout`
- `delivered_wake_was_owed`
- `undeliverable_wake_was_owed`
- `no_wake_is_both_delivered_and_undeliverable`
- `owner_not_found_wake_was_owed`
- `owner_not_found_wake_has_no_other_end`
- `evidence_baseline_only_on_an_opened_wait`
- `judged_over_entries_only_on_an_opened_wait`
- `close_first_wake_only_ends_a_wait_for_evidence_or_over_entries`
- `item_closed_is_a_wait_for_evidence_its_items_close_ended`

## Transitions
### `PermitWaitTimerRetirementSatisfied`
- From: `Satisfied`
- On: `PermitWaitTimerRetirement`()
- Guards:
  - `waiter_settled`
  - `owner_settled`
- To: `Satisfied`

### `PermitWaitTimerRetirementTimedOut`
- From: `TimedOut`
- On: `PermitWaitTimerRetirement`()
- Guards:
  - `waiter_settled`
  - `owner_settled`
- To: `TimedOut`

### `PermitWaitTimerRetirementItemClosed`
- From: `ItemClosed`
- On: `PermitWaitTimerRetirement`()
- Guards:
  - `waiter_settled`
  - `owner_settled`
- To: `ItemClosed`

### `WakeObservationOwnerMissing`
- From: `Waiting`
- On: `ClassifyWakeObservation`(evidence, fresh)
- Guards:
  - ``
- Emits: `WakeObservationClassified`
- To: `Waiting`

### `WakeObservationHolderRefused`
- From: `Waiting`
- On: `ClassifyWakeObservation`(evidence, fresh)
- Guards:
  - ``
- Emits: `WakeObservationClassified`
- To: `Waiting`

### `WakeObservationCachedForAge`
- From: `Waiting`
- On: `ClassifyWakeObservation`(evidence, fresh)
- Guards:
  - ``
- Emits: `WakeObservationClassified`
- To: `Waiting`

### `WakeObservationSessionRefused`
- From: `Waiting`
- On: `ClassifyWakeObservation`(evidence, fresh)
- Guards:
  - ``
- Emits: `WakeObservationClassified`
- To: `Waiting`

### `WakeObservationRetry`
- From: `Waiting`
- On: `ClassifyWakeObservation`(evidence, fresh)
- Guards:
  - ``
- Emits: `WakeObservationClassified`
- To: `Waiting`

### `WakeObservationKeep`
- From: `Waiting`
- On: `ClassifyWakeObservation`(evidence, fresh)
- Guards:
  - ``
- Emits: `WakeObservationClassified`
- To: `Waiting`

### `WakeAgeReached`
- From: `Waiting`
- On: `ClassifyWakeAge`(deadline_ms, observed_at_utc_ms)
- Guards:
  - ``
- Emits: `WakeAgeClassified`
- To: `Waiting`

### `WakeAgeBefore`
- From: `Waiting`
- On: `ClassifyWakeAge`(deadline_ms, observed_at_utc_ms)
- Guards:
  - ``
- Emits: `WakeAgeClassified`
- To: `Waiting`

### `DecideWakeBlocked`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `DecideWakeRetain`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `DecideWakeRetry`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `DecideWakeUnanswered`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `DecideWakeLookup`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `DecideWakeNameCutoff`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `DecideWakeDenied`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `DecideWakeDeliver`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `DecideWakeReduced`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `DecideWakeReportAbsent`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `DecideWakeReportRefused`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `DecideWakeReportGone`
- From: `Waiting`
- On: `DecideWake`(recipient, form, standing, access, fresh, mandate, aged)
- Guards:
  - ``
- Emits: `WakeDecided`
- To: `Waiting`

### `Open`
- From: `Waiting`
- On: `Open`(deadline_utc_ms, evidence_baseline, over_entries)
- Guards:
  - `not_opened`
- Emits: `WaitOpened`
- To: `Waiting`

### `ObserveDeadlineNotDue`
- From: `Waiting`
- On: `ObserveDeadline`(observed_at_utc_ms, owner_holds_item)
- Guards:
  - `deadline_not_reached`
- Emits: `WaitDeadlineObserved`
- To: `Waiting`

### `ObserveDeadlineTimedOut`
- From: `Waiting`
- On: `ObserveDeadline`(observed_at_utc_ms, owner_holds_item)
- Guards:
  - `deadline_reached`
  - `owner_holds_item`
- Emits: `WaitDeadlineObserved`, `WaiterWakeOwed`, `OwnerWakeOwed`
- To: `TimedOut`

### `ObserveDeadlineTimedOutNoOwner`
- From: `Waiting`
- On: `ObserveDeadline`(observed_at_utc_ms, owner_holds_item)
- Guards:
  - `deadline_reached`
  - `no_owner_holds_item`
- Emits: `WaitDeadlineObserved`, `WaiterWakeOwed`
- To: `TimedOut`

### `ObserveDeadlineSatisfied`
- From: `Satisfied`
- On: `ObserveDeadline`(observed_at_utc_ms, owner_holds_item)
- Emits: `WaitDeadlineObserved`
- To: `Satisfied`

### `ObserveDeadlineAlreadyTimedOut`
- From: `TimedOut`
- On: `ObserveDeadline`(observed_at_utc_ms, owner_holds_item)
- Emits: `WaitDeadlineObserved`
- To: `TimedOut`

### `ObserveConditionMetWaiting`
- From: `Waiting`
- On: `ObserveConditionMet`(at_utc_ms)
- Guards:
  - `opened`
  - `waits_for_a_close`
- Emits: `WaitConditionObserved`, `WaiterWakeOwed`
- To: `Satisfied`

### `ObserveConditionMetSatisfied`
- From: `Satisfied`
- On: `ObserveConditionMet`(at_utc_ms)
- Guards:
  - `waits_for_a_close`
- Emits: `WaitConditionObserved`
- To: `Satisfied`

### `ObserveConditionMetTimedOut`
- From: `TimedOut`
- On: `ObserveConditionMet`(at_utc_ms)
- Guards:
  - `waits_for_a_close`
- Emits: `WaitConditionObserved`
- To: `TimedOut`

### `RecordWakeDeliveredWaiting`
- From: `Waiting`
- On: `RecordWakeDelivered`(recipient)
- Emits: `WakeDeliveryObserved`
- To: `Waiting`

### `RecordWaiterWakeDeliveredSatisfied`
- From: `Satisfied`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `RecordWaiterWakeAlreadyDeliveredSatisfied`
- From: `Satisfied`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `RecordOwnerWakeNotOwedSatisfied`
- From: `Satisfied`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_owner`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `RecordWaiterWakeDeliveredTimedOut`
- From: `TimedOut`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `RecordWaiterWakeAlreadyDeliveredTimedOut`
- From: `TimedOut`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `RecordOwnerWakeDeliveredTimedOut`
- From: `TimedOut`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `RecordOwnerWakeAlreadyDeliveredTimedOut`
- From: `TimedOut`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_owner`
  - `owed`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `RecordOwnerWakeNotOwedTimedOut`
- From: `TimedOut`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_owner`
  - `not_owed`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied`
- From: `Satisfied`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut`
- From: `TimedOut`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut`
- From: `TimedOut`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `RecordWakeUndeliverableWaiting`
- From: `Waiting`
- On: `RecordWakeUndeliverable`(recipient)
- Emits: `WakeDeliveryObserved`
- To: `Waiting`

### `EndWaiterWakeUndeliverableSatisfied`
- From: `Satisfied`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `EndWaiterWakeAlreadyUndeliverableSatisfied`
- From: `Satisfied`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `EndWaiterWakeAlreadyDeliveredSatisfied`
- From: `Satisfied`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `EndOwnerWakeNotOwedSatisfied`
- From: `Satisfied`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_owner`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `EndWaiterWakeUndeliverableTimedOut`
- From: `TimedOut`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `EndWaiterWakeAlreadyUndeliverableTimedOut`
- From: `TimedOut`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `EndWaiterWakeAlreadyDeliveredTimedOut`
- From: `TimedOut`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `EndOwnerWakeUndeliverableTimedOut`
- From: `TimedOut`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `EndOwnerWakeAlreadyUndeliverableTimedOut`
- From: `TimedOut`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `EndOwnerWakeAlreadyDeliveredTimedOut`
- From: `TimedOut`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_owner`
  - `owed`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `EndOwnerWakeNotOwedTimedOut`
- From: `TimedOut`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_owner`
  - `not_owed`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `OwnerNotFoundWakeNotOwedWaiting`
- From: `Waiting`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Emits: `WakeDeliveryObserved`
- To: `Waiting`

### `OwnerNotFoundOwnerWakeNotOwedSatisfied`
- From: `Satisfied`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `OwnerNotFoundOwnerWakeNotOwedTimedOut`
- From: `TimedOut`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `not_owed`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `OwnerNotFoundWaiterWakeEndedSatisfied`
- From: `Satisfied`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_reached`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `OwnerNotFoundWaiterWakeTooEarlySatisfied`
- From: `Satisfied`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_not_reached`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied`
- From: `Satisfied`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied`
- From: `Satisfied`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied`
- From: `Satisfied`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `OwnerNotFoundWaiterWakeEndedTimedOut`
- From: `TimedOut`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_reached`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `OwnerNotFoundWaiterWakeTooEarlyTimedOut`
- From: `TimedOut`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_not_reached`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut`
- From: `TimedOut`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut`
- From: `TimedOut`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut`
- From: `TimedOut`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `OwnerNotFoundOwnerWakeEndedTimedOut`
- From: `TimedOut`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_reached`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `OwnerNotFoundOwnerWakeTooEarlyTimedOut`
- From: `TimedOut`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_not_reached`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut`
- From: `TimedOut`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut`
- From: `TimedOut`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut`
- From: `TimedOut`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `owed`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `NeverDeliveredHereWakeNotOwedWaiting`
- From: `Waiting`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Emits: `WakeDeliveryObserved`
- To: `Waiting`

### `NeverDeliveredHereOwnerWakeNotOwedSatisfied`
- From: `Satisfied`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `NeverDeliveredHereOwnerWakeNotOwedTimedOut`
- From: `TimedOut`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `not_owed`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `NeverDeliveredHereWaiterWakeEndedSatisfied`
- From: `Satisfied`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_reached`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `NeverDeliveredHereWaiterWakeTooEarlySatisfied`
- From: `Satisfied`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_not_reached`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied`
- From: `Satisfied`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied`
- From: `Satisfied`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied`
- From: `Satisfied`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `NeverDeliveredHereWaiterWakeEndedTimedOut`
- From: `TimedOut`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_reached`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `NeverDeliveredHereWaiterWakeTooEarlyTimedOut`
- From: `TimedOut`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_not_reached`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut`
- From: `TimedOut`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut`
- From: `TimedOut`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut`
- From: `TimedOut`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `NeverDeliveredHereOwnerWakeEndedTimedOut`
- From: `TimedOut`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_reached`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `NeverDeliveredHereOwnerWakeTooEarlyTimedOut`
- From: `TimedOut`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_not_reached`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut`
- From: `TimedOut`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut`
- From: `TimedOut`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut`
- From: `TimedOut`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
  - `owed`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied`
- From: `Satisfied`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `EndWaiterWakeAlreadyOwnerNotFoundSatisfied`
- From: `Satisfied`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `Satisfied`

### `RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut`
- From: `TimedOut`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `EndWaiterWakeAlreadyOwnerNotFoundTimedOut`
- From: `TimedOut`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut`
- From: `TimedOut`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `EndOwnerWakeAlreadyOwnerNotFoundTimedOut`
- From: `TimedOut`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_owner`
  - `owed`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `TimedOut`

### `ObserveEvidenceCountAboveBaseline`
- From: `Waiting`
- On: `ObserveEvidenceCount`(evidence_count, at_utc_ms)
- Guards:
  - `above_baseline`
- Emits: `WaitEvidenceObserved`, `WaiterWakeOwed`
- To: `Satisfied`

### `ObserveEvidenceCountNotAboveBaseline`
- From: `Waiting`
- On: `ObserveEvidenceCount`(evidence_count, at_utc_ms)
- Guards:
  - `not_above_baseline`
- Emits: `WaitEvidenceObserved`
- To: `Waiting`

### `ObserveEvidenceCountSatisfied`
- From: `Satisfied`
- On: `ObserveEvidenceCount`(evidence_count, at_utc_ms)
- Guards:
  - `waits_for_evidence`
- Emits: `WaitEvidenceObserved`
- To: `Satisfied`

### `ObserveEvidenceCountTimedOut`
- From: `TimedOut`
- On: `ObserveEvidenceCount`(evidence_count, at_utc_ms)
- Guards:
  - `waits_for_evidence`
- Emits: `WaitEvidenceObserved`
- To: `TimedOut`

### `ObserveItemClosedWaiting`
- From: `Waiting`
- On: `ObserveItemClosed`(at_utc_ms)
- Guards:
  - `waits_for_evidence`
- Emits: `WaitEvidenceObserved`, `WaiterWakeOwed`
- To: `ItemClosed`

### `ObserveItemClosedSatisfied`
- From: `Satisfied`
- On: `ObserveItemClosed`(at_utc_ms)
- Guards:
  - `ends_with_its_item`
- Emits: `WaitEvidenceObserved`
- To: `Satisfied`

### `ObserveItemClosedTimedOut`
- From: `TimedOut`
- On: `ObserveItemClosed`(at_utc_ms)
- Guards:
  - `ends_with_its_item`
- Emits: `WaitEvidenceObserved`
- To: `TimedOut`

### `ObserveItemClosedWaitingForACloseOverEntries`
- From: `Waiting`
- On: `ObserveItemClosed`(at_utc_ms)
- Guards:
  - `for_a_close_over_entries`
- Emits: `WaitEvidenceObserved`, `WaiterWakeOwed`
- To: `Satisfied`

### `ObserveDeadlineItemClosed`
- From: `ItemClosed`
- On: `ObserveDeadline`(observed_at_utc_ms, owner_holds_item)
- Emits: `WaitDeadlineObserved`
- To: `ItemClosed`

### `ObserveEvidenceCountItemClosed`
- From: `ItemClosed`
- On: `ObserveEvidenceCount`(evidence_count, at_utc_ms)
- Emits: `WaitEvidenceObserved`
- To: `ItemClosed`

### `ObserveItemClosedItemClosed`
- From: `ItemClosed`
- On: `ObserveItemClosed`(at_utc_ms)
- Emits: `WaitEvidenceObserved`
- To: `ItemClosed`

### `RecordWaiterWakeDeliveredItemClosed`
- From: `ItemClosed`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `RecordWaiterWakeAlreadyDeliveredItemClosed`
- From: `ItemClosed`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `RecordOwnerWakeNotOwedItemClosed`
- From: `ItemClosed`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_owner`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed`
- From: `ItemClosed`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `EndWaiterWakeUndeliverableItemClosed`
- From: `ItemClosed`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `EndWaiterWakeAlreadyUndeliverableItemClosed`
- From: `ItemClosed`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `EndWaiterWakeAlreadyDeliveredItemClosed`
- From: `ItemClosed`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `EndOwnerWakeNotOwedItemClosed`
- From: `ItemClosed`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_owner`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `OwnerNotFoundOwnerWakeNotOwedItemClosed`
- From: `ItemClosed`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `OwnerNotFoundWaiterWakeEndedItemClosed`
- From: `ItemClosed`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_reached`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `OwnerNotFoundWaiterWakeTooEarlyItemClosed`
- From: `ItemClosed`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_not_reached`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed`
- From: `ItemClosed`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed`
- From: `ItemClosed`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed`
- From: `ItemClosed`
- On: `RecordWakeOwnerNotFound`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `NeverDeliveredHereOwnerWakeNotOwedItemClosed`
- From: `ItemClosed`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_owner`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `NeverDeliveredHereWaiterWakeEndedItemClosed`
- From: `ItemClosed`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_reached`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `NeverDeliveredHereWaiterWakeTooEarlyItemClosed`
- From: `ItemClosed`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `not_owner_not_found`
  - `age_not_reached`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed`
- From: `ItemClosed`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed`
- From: `ItemClosed`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `undeliverable`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed`
- From: `ItemClosed`
- On: `RecordWakeNeverDeliveredHere`(recipient, observed_at_utc_ms)
- Guards:
  - `to_waiter`
  - `delivered`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed`
- From: `ItemClosed`
- On: `RecordWakeDelivered`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

### `EndWaiterWakeAlreadyOwnerNotFoundItemClosed`
- From: `ItemClosed`
- On: `RecordWakeUndeliverable`(recipient)
- Guards:
  - `to_waiter`
  - `not_delivered`
  - `not_undeliverable`
  - `owner_not_found`
- Emits: `WakeDeliveryObserved`
- To: `ItemClosed`

## Coverage
### Code Anchors
- `work_wait_lifecycle` (machine `WorkWaitLifecycleMachine`): `crates/meerkat-workgraph/src/wait_machine.rs` — WorkWaitMachine domain-facing lifecycle transition seam over Open, ObserveDeadline, ObserveConditionMet, RecordWakeDelivered, RecordWakeUndeliverable, RecordWakeOwnerNotFound, RecordWakeNeverDeliveredHere, ObserveEvidenceCount, and ObserveItemClosed; effects WaitOpened, WaitDeadlineObserved, WaitConditionObserved, WaiterWakeOwed, OwnerWakeOwed, WakeDeliveryObserved, WaitEvidenceObserved; invariants waiting_has_no_end, ended_wait_records_its_end, timeout_never_precedes_its_deadline, owner_wake_only_at_timeout, delivered_wake_was_owed, undeliverable_wake_was_owed, no_wake_is_both_delivered_and_undeliverable, owner_not_found_wake_was_owed, owner_not_found_wake_has_no_other_end, evidence_baseline_only_on_an_opened_wait, judged_over_entries_only_on_an_opened_wait, close_first_wake_only_ends_a_wait_for_evidence_or_over_entries, item_closed_is_a_wait_for_evidence_its_items_close_ended; the fixed deadline, the evidence baseline of a wait for evidence, whether a wait is judged over its item's entries, the one ending of a wait, the wakes that ending owes, and how each of them ends: delivered, undeliverable, or because its owner was not found until the deadline plus a fixed age had passed. It authorizes timer retirement and decides each wake from the observation, age, recipient and delivery evidence.

### Scenarios
- `work_wait_deadline_or_condition` — A wait opened with a fixed deadline ends exactly once, by its condition being met or by a deadline observation at or after the deadline; a wait opened with an evidence baseline is satisfied by the first observed evidence count above that baseline and is ended by the close of its item with a wake cause that says the close came first, a count at or below the baseline changes nothing, and each kind of wait refuses the inputs of the other kind; a wait for evidence that the close of its item ends before its condition is met ends in a phase of its own, ItemClosed, in which every report about its waiter's wake has the arm phase Satisfied has; a wait for a close judged over its item's entries is ended by the close of the item itself as Satisfied with the same close-first cause, and a wait for the close of the item itself refuses that input; the ending owes the waiter one wake and, at a timeout while an owner holds the item, that owner one wake; an early deadline observation and every later observation of either kind change nothing and owe no wake; each owed wake is recorded as delivered once, and a report for a wake that is not owed or already delivered changes nothing; an owed wake whose recipient can never be woken ends as undeliverable once, is never delivered afterwards, and a delivered wake is never labelled undeliverable; an owed wake whose owner no host finds stays owed until an observation at or after the deadline plus seven days, then ends once as owner not found; an owed wake that a host which holds its recipient states it will never deliver stays owed until an observation at or after the deadline plus seven days, then ends once as undeliverable; and a wake that ended one way is never relabelled
