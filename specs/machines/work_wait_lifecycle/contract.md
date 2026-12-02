# WorkWaitLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::work_wait_lifecycle`

## State
- Phase enum: `Waiting | Satisfied | TimedOut`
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

## Inputs
- `Open`(deadline_utc_ms: u64)
- `ObserveDeadline`(observed_at_utc_ms: u64, owner_holds_item: Bool)
- `ObserveConditionMet`(at_utc_ms: u64)
- `RecordWakeDelivered`(recipient: WorkWaitWakeRecipient)
- `RecordWakeUndeliverable`(recipient: WorkWaitWakeRecipient)
- `RecordWakeOwnerNotFound`(recipient: WorkWaitWakeRecipient, observed_at_utc_ms: u64)
- `RecordWakeNeverDeliveredHere`(recipient: WorkWaitWakeRecipient, observed_at_utc_ms: u64)

## Signals

## Effects
- `WaitOpened`(deadline_utc_ms: u64)
- `WaitDeadlineObserved`(verdict: WorkWaitDeadlineVerdict)
- `WaitConditionObserved`(verdict: WorkWaitConditionVerdict)
- `WaiterWakeOwed`(reason: WorkWaitWakeCause)
- `OwnerWakeOwed`(reason: WorkWaitWakeCause)
- `WakeDeliveryObserved`(verdict: WorkWaitWakeDeliveryVerdict)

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

## Transitions
### `Open`
- From: `Waiting`
- On: `Open`(deadline_utc_ms)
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
- Emits: `WaitConditionObserved`, `WaiterWakeOwed`
- To: `Satisfied`

### `ObserveConditionMetSatisfied`
- From: `Satisfied`
- On: `ObserveConditionMet`(at_utc_ms)
- Emits: `WaitConditionObserved`
- To: `Satisfied`

### `ObserveConditionMetTimedOut`
- From: `TimedOut`
- On: `ObserveConditionMet`(at_utc_ms)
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

## Coverage
### Code Anchors
- `work_wait_lifecycle` (machine `WorkWaitLifecycleMachine`): `crates/meerkat-workgraph/src/wait_machine.rs` — WorkWaitMachine domain-facing lifecycle transition seam over Open, ObserveDeadline, ObserveConditionMet, RecordWakeDelivered, RecordWakeUndeliverable, and RecordWakeOwnerNotFound; effects WaitOpened, WaitDeadlineObserved, WaitConditionObserved, WaiterWakeOwed, OwnerWakeOwed, WakeDeliveryObserved; invariants waiting_has_no_end, ended_wait_records_its_end, timeout_never_precedes_its_deadline, owner_wake_only_at_timeout, delivered_wake_was_owed, undeliverable_wake_was_owed, no_wake_is_both_delivered_and_undeliverable, owner_not_found_wake_was_owed, owner_not_found_wake_has_no_other_end; the fixed deadline, the one ending of a wait, the wakes that ending owes, and how each of them ends: delivered, undeliverable, or because its owner was not found until the deadline plus a fixed age had passed

### Scenarios
- `work_wait_deadline_or_condition` — A wait opened with a fixed deadline ends exactly once, by its condition being met or by a deadline observation at or after the deadline; the ending owes the waiter one wake and, at a timeout while an owner holds the item, that owner one wake; an early deadline observation and every later observation of either kind change nothing and owe no wake; each owed wake is recorded as delivered once, and a report for a wake that is not owed or already delivered changes nothing; an owed wake whose recipient can never be woken ends as undeliverable once, is never delivered afterwards, and a delivered wake is never labelled undeliverable; an owed wake whose owner no host finds stays owed until an observation at or after the deadline plus seven days, then ends once as owner not found, and a wake that ended one way is never relabelled
