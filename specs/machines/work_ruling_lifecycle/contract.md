# WorkRulingLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `2`
- Rust owner: `self` / `catalog::dsl::work_ruling_lifecycle`

## State
- Phase enum: `Absent | Proposed | Ruled | Superseded | Revoked | Spent | Deleted`
- `replaced_another`: `Bool`

## Inputs
- `Propose`(actor: WorkRulingActorRelation, expected_version: u64, responsibility_version: u64, affects_under: Bool)
- `Answer`(actor: WorkRulingActorRelation, expected_version: u64, responsibility_version: u64)
- `Rule`(actor: WorkRulingActorRelation, expected_version: u64, responsibility_version: u64, scope_within_binding: Bool, exceptions_within: Bool, replaces: WorkRulingReplaced, replacement_covers: Bool, host_answers_installed: Bool, grant: WorkRulingGrantAnswer)
- `Supersede`(of_this_responsibility: Bool)
- `Withdraw`(actor: WorkRulingActorRelation, expected_version: u64, responsibility_version: u64, original_decider: Bool, scope_within_binding: Bool, action: WorkRulingWithdrawal, spendable: Bool, grant: WorkRulingGrantAnswer)

## Signals

## Effects
- `RulingMoved`(to: WorkRulingLifecyclePhase)
- `AnswerRecorded`
- `ReplacedRulingSuperseded`
- `InputRefused`(reason: WorkRulingLifecycleRefusal)
- `InputInvalid`(reason: WorkRulingLifecycleInvalid)
- `FactsRequired`(facts: WorkRulingFactsNeeded)

## Helpers
- `takes_part`(actor: WorkRulingActorRelation) -> `Bool`
- `takes_part_without_deciding`(actor: WorkRulingActorRelation) -> `Bool`
- `replacement_admitted`(replaces: WorkRulingReplaced, replacement_covers: Bool) -> `Bool`

## Invariants
- `only_a_ruling_replaces`

## Transitions
### `ProposeUnboundAbsent`
- From: `Absent`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `ProposeUnboundProposed`
- From: `Proposed`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Proposed`

### `ProposeUnboundRuled`
- From: `Ruled`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Ruled`

### `ProposeUnboundSuperseded`
- From: `Superseded`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Superseded`

### `ProposeUnboundRevoked`
- From: `Revoked`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Revoked`

### `ProposeUnboundSpent`
- From: `Spent`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Spent`

### `ProposeUnboundDeleted`
- From: `Deleted`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Deleted`

### `ProposeNoPartAbsent`
- From: `Absent`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Absent`

### `ProposeNoPartProposed`
- From: `Proposed`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Proposed`

### `ProposeNoPartRuled`
- From: `Ruled`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Ruled`

### `ProposeNoPartSuperseded`
- From: `Superseded`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Superseded`

### `ProposeNoPartRevoked`
- From: `Revoked`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Revoked`

### `ProposeNoPartSpent`
- From: `Spent`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Spent`

### `ProposeNoPartDeleted`
- From: `Deleted`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Deleted`

### `ProposeStaleAbsent`
- From: `Absent`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Absent`

### `ProposeStaleProposed`
- From: `Proposed`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Proposed`

### `ProposeStaleRuled`
- From: `Ruled`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Ruled`

### `ProposeStaleSuperseded`
- From: `Superseded`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Superseded`

### `ProposeStaleRevoked`
- From: `Revoked`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Revoked`

### `ProposeStaleSpent`
- From: `Spent`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Spent`

### `ProposeStaleDeleted`
- From: `Deleted`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Deleted`

### `ProposeOnExistingProposed`
- From: `Proposed`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputInvalid`
- To: `Proposed`

### `ProposeOnExistingRuled`
- From: `Ruled`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputInvalid`
- To: `Ruled`

### `ProposeOnExistingSuperseded`
- From: `Superseded`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputInvalid`
- To: `Superseded`

### `ProposeOnExistingRevoked`
- From: `Revoked`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputInvalid`
- To: `Revoked`

### `ProposeOnExistingSpent`
- From: `Spent`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputInvalid`
- To: `Spent`

### `ProposeOnExistingDeleted`
- From: `Deleted`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputInvalid`
- To: `Deleted`

### `ProposeWorkNotUnder`
- From: `Absent`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `this_version`
  - `work_elsewhere`
- Emits: `InputRefused`
- To: `Absent`

### `Propose`
- From: `Absent`
- On: `Propose`(actor, expected_version, responsibility_version, affects_under)
- Guards:
  - `takes_part`
  - `this_version`
  - `work_under`
- Emits: `RulingMoved`
- To: `Proposed`

### `AnswerUnboundAbsent`
- From: `Absent`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `AnswerUnboundProposed`
- From: `Proposed`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Proposed`

### `AnswerUnboundRuled`
- From: `Ruled`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Ruled`

### `AnswerUnboundSuperseded`
- From: `Superseded`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Superseded`

### `AnswerUnboundRevoked`
- From: `Revoked`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Revoked`

### `AnswerUnboundSpent`
- From: `Spent`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Spent`

### `AnswerUnboundDeleted`
- From: `Deleted`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Deleted`

### `AnswerNoPartAbsent`
- From: `Absent`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Absent`

### `AnswerNoPartProposed`
- From: `Proposed`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Proposed`

### `AnswerNoPartRuled`
- From: `Ruled`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Ruled`

### `AnswerNoPartSuperseded`
- From: `Superseded`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Superseded`

### `AnswerNoPartRevoked`
- From: `Revoked`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Revoked`

### `AnswerNoPartSpent`
- From: `Spent`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Spent`

### `AnswerNoPartDeleted`
- From: `Deleted`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Deleted`

### `AnswerStaleAbsent`
- From: `Absent`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Absent`

### `AnswerStaleProposed`
- From: `Proposed`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Proposed`

### `AnswerStaleRuled`
- From: `Ruled`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Ruled`

### `AnswerStaleSuperseded`
- From: `Superseded`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Superseded`

### `AnswerStaleRevoked`
- From: `Revoked`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Revoked`

### `AnswerStaleSpent`
- From: `Spent`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Spent`

### `AnswerStaleDeleted`
- From: `Deleted`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `another_version`
- Emits: `InputRefused`
- To: `Deleted`

### `AnswerNoProposal`
- From: `Absent`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputRefused`
- To: `Absent`

### `AnswerNotOpenRuled`
- From: `Ruled`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputRefused`
- To: `Ruled`

### `AnswerNotOpenSuperseded`
- From: `Superseded`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputRefused`
- To: `Superseded`

### `AnswerNotOpenRevoked`
- From: `Revoked`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputRefused`
- To: `Revoked`

### `AnswerNotOpenSpent`
- From: `Spent`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputRefused`
- To: `Spent`

### `AnswerNotOpenDeleted`
- From: `Deleted`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `InputRefused`
- To: `Deleted`

### `Answer`
- From: `Proposed`
- On: `Answer`(actor, expected_version, responsibility_version)
- Guards:
  - `takes_part`
  - `this_version`
- Emits: `AnswerRecorded`
- To: `Proposed`

### `RuleUnboundAbsent`
- From: `Absent`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `RuleUnboundProposed`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Proposed`

### `RuleUnboundRuled`
- From: `Ruled`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Ruled`

### `RuleUnboundSuperseded`
- From: `Superseded`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Superseded`

### `RuleUnboundRevoked`
- From: `Revoked`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Revoked`

### `RuleUnboundSpent`
- From: `Spent`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Spent`

### `RuleUnboundDeleted`
- From: `Deleted`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Deleted`

### `RuleNoPartAbsent`
- From: `Absent`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Absent`

### `RuleNoPartProposed`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Proposed`

### `RuleNoPartRuled`
- From: `Ruled`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Ruled`

### `RuleNoPartSuperseded`
- From: `Superseded`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Superseded`

### `RuleNoPartRevoked`
- From: `Revoked`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Revoked`

### `RuleNoPartSpent`
- From: `Spent`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Spent`

### `RuleNoPartDeleted`
- From: `Deleted`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Deleted`

### `RuleNotDeciderAbsent`
- From: `Absent`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Absent`

### `RuleNotDeciderProposed`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Proposed`

### `RuleNotDeciderRuled`
- From: `Ruled`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Ruled`

### `RuleNotDeciderSuperseded`
- From: `Superseded`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Superseded`

### `RuleNotDeciderRevoked`
- From: `Revoked`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Revoked`

### `RuleNotDeciderSpent`
- From: `Spent`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Spent`

### `RuleNotDeciderDeleted`
- From: `Deleted`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Deleted`

### `RuleStaleAbsent`
- From: `Absent`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Absent`

### `RuleStaleProposed`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Proposed`

### `RuleStaleRuled`
- From: `Ruled`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Ruled`

### `RuleStaleSuperseded`
- From: `Superseded`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Superseded`

### `RuleStaleRevoked`
- From: `Revoked`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Revoked`

### `RuleStaleSpent`
- From: `Spent`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Spent`

### `RuleStaleDeleted`
- From: `Deleted`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Deleted`

### `RuleNoProposal`
- From: `Absent`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
- Emits: `InputRefused`
- To: `Absent`

### `RuleNotOpenRuled`
- From: `Ruled`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
- Emits: `InputRefused`
- To: `Ruled`

### `RuleNotOpenSuperseded`
- From: `Superseded`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
- Emits: `InputRefused`
- To: `Superseded`

### `RuleNotOpenRevoked`
- From: `Revoked`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
- Emits: `InputRefused`
- To: `Revoked`

### `RuleNotOpenSpent`
- From: `Spent`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
- Emits: `InputRefused`
- To: `Spent`

### `RuleNotOpenDeleted`
- From: `Deleted`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
- Emits: `InputRefused`
- To: `Deleted`

### `RuleOutsideScope`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
  - `outside_the_bound_scope`
- Emits: `InputRefused`
- To: `Proposed`

### `RuleExceptionOutside`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
  - `within_the_bound_scope`
  - `an_exception_about_other_work`
- Emits: `InputRefused`
- To: `Proposed`

### `RuleReplacedNotOperative`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
  - `within_the_bound_scope`
  - `exceptions_about_affected_work`
  - `replaced_is_not_operative`
- Emits: `InputRefused`
- To: `Proposed`

### `RuleReplacementTooNarrow`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
  - `within_the_bound_scope`
  - `exceptions_about_affected_work`
  - `replaced_is_operative`
  - `replaced_decided_more`
- Emits: `InputRefused`
- To: `Proposed`

### `RuleNoHost`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
  - `within_the_bound_scope`
  - `exceptions_about_affected_work`
  - `replacement_admitted`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Proposed`

### `RuleNeedsGrant`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
  - `within_the_bound_scope`
  - `exceptions_about_affected_work`
  - `replacement_admitted`
  - `host_answers`
  - `grant_not_asked`
- Emits: `FactsRequired`
- To: `Proposed`

### `RuleNotGranted`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
  - `within_the_bound_scope`
  - `exceptions_about_affected_work`
  - `replacement_admitted`
  - `host_answers`
  - `not_granted`
- Emits: `InputRefused`
- To: `Proposed`

### `RuleGrantNotKnown`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
  - `within_the_bound_scope`
  - `exceptions_about_affected_work`
  - `replacement_admitted`
  - `host_answers`
  - `grant_not_known`
- Emits: `InputRefused`
- To: `Proposed`

### `RuleFirst`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
  - `within_the_bound_scope`
  - `exceptions_about_affected_work`
  - `replaces_nothing`
  - `host_answers`
  - `granted`
- Emits: `RulingMoved`
- To: `Ruled`

### `RuleReplacing`
- From: `Proposed`
- On: `Rule`(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
- Guards:
  - `decider`
  - `this_version`
  - `within_the_bound_scope`
  - `exceptions_about_affected_work`
  - `replaced_is_operative`
  - `replacement_decides_as_much`
  - `host_answers`
  - `granted`
- Emits: `RulingMoved`, `ReplacedRulingSuperseded`
- To: `Ruled`

### `SupersedeNotOperativeAbsent`
- From: `Absent`
- On: `Supersede`(of_this_responsibility)
- Emits: `InputRefused`
- To: `Absent`

### `SupersedeNotOperativeProposed`
- From: `Proposed`
- On: `Supersede`(of_this_responsibility)
- Emits: `InputRefused`
- To: `Proposed`

### `SupersedeNotOperativeSuperseded`
- From: `Superseded`
- On: `Supersede`(of_this_responsibility)
- Emits: `InputRefused`
- To: `Superseded`

### `SupersedeNotOperativeRevoked`
- From: `Revoked`
- On: `Supersede`(of_this_responsibility)
- Emits: `InputRefused`
- To: `Revoked`

### `SupersedeNotOperativeSpent`
- From: `Spent`
- On: `Supersede`(of_this_responsibility)
- Emits: `InputRefused`
- To: `Spent`

### `SupersedeNotOperativeDeleted`
- From: `Deleted`
- On: `Supersede`(of_this_responsibility)
- Emits: `InputRefused`
- To: `Deleted`

### `SupersedeOfAnotherResponsibility`
- From: `Ruled`
- On: `Supersede`(of_this_responsibility)
- Guards:
  - `another_responsibility`
- Emits: `InputRefused`
- To: `Ruled`

### `Supersede`
- From: `Ruled`
- On: `Supersede`(of_this_responsibility)
- Guards:
  - `this_responsibility`
- Emits: `RulingMoved`
- To: `Superseded`

### `WithdrawUnboundAbsent`
- From: `Absent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `WithdrawUnboundProposed`
- From: `Proposed`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Proposed`

### `WithdrawUnboundRuled`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Ruled`

### `WithdrawUnboundSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawUnboundRevoked`
- From: `Revoked`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Revoked`

### `WithdrawUnboundSpent`
- From: `Spent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Spent`

### `WithdrawUnboundDeleted`
- From: `Deleted`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Deleted`

### `WithdrawNoPartAbsent`
- From: `Absent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Absent`

### `WithdrawNoPartProposed`
- From: `Proposed`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Proposed`

### `WithdrawNoPartRuled`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Ruled`

### `WithdrawNoPartSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawNoPartRevoked`
- From: `Revoked`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Revoked`

### `WithdrawNoPartSpent`
- From: `Spent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Spent`

### `WithdrawNoPartDeleted`
- From: `Deleted`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Deleted`

### `WithdrawNotDeciderAbsent`
- From: `Absent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Absent`

### `WithdrawNotDeciderProposed`
- From: `Proposed`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Proposed`

### `WithdrawNotDeciderRuled`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Ruled`

### `WithdrawNotDeciderSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawNotDeciderRevoked`
- From: `Revoked`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Revoked`

### `WithdrawNotDeciderSpent`
- From: `Spent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Spent`

### `WithdrawNotDeciderDeleted`
- From: `Deleted`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `not_the_decider`
- Emits: `InputRefused`
- To: `Deleted`

### `WithdrawStaleAbsent`
- From: `Absent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Absent`

### `WithdrawStaleProposed`
- From: `Proposed`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Proposed`

### `WithdrawStaleRuled`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Ruled`

### `WithdrawStaleSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawStaleRevoked`
- From: `Revoked`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Revoked`

### `WithdrawStaleSpent`
- From: `Spent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Spent`

### `WithdrawStaleDeleted`
- From: `Deleted`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `another_version`
- Emits: `InputRefused`
- To: `Deleted`

### `WithdrawNotOperativeAbsent`
- From: `Absent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
- Emits: `InputRefused`
- To: `Absent`

### `WithdrawNotOperativeProposed`
- From: `Proposed`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
- Emits: `InputRefused`
- To: `Proposed`

### `WithdrawNotOperativeDeleted`
- From: `Deleted`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
- Emits: `InputRefused`
- To: `Deleted`

### `WithdrawAnotherDecidersRulingRuled`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `another_decider`
- Emits: `InputRefused`
- To: `Ruled`

### `WithdrawAnotherDecidersRulingSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `another_decider`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawAnotherDecidersRulingRevoked`
- From: `Revoked`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `another_decider`
- Emits: `InputRefused`
- To: `Revoked`

### `WithdrawAnotherDecidersRulingSpent`
- From: `Spent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `another_decider`
- Emits: `InputRefused`
- To: `Spent`

### `WithdrawOutsideScopeRuled`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `outside_the_bound_scope`
- Emits: `InputRefused`
- To: `Ruled`

### `WithdrawOutsideScopeSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `outside_the_bound_scope`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawOutsideScopeRevoked`
- From: `Revoked`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `outside_the_bound_scope`
- Emits: `InputRefused`
- To: `Revoked`

### `WithdrawOutsideScopeSpent`
- From: `Spent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `outside_the_bound_scope`
- Emits: `InputRefused`
- To: `Spent`

### `WithdrawHistoricalSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `retain_history`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawHistoricalRevoked`
- From: `Revoked`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `retain_history`
- Emits: `InputRefused`
- To: `Revoked`

### `WithdrawHistoricalSpent`
- From: `Spent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `retain_history`
- Emits: `InputRefused`
- To: `Spent`

### `SpendUnavailable`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `spend`
  - `not_spendable`
- Emits: `InputRefused`
- To: `Ruled`

### `WithdrawNeedsGrant`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `terms_allow`
  - `grant_not_asked`
- Emits: `FactsRequired`
- To: `Ruled`

### `DeleteNeedsGrantSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `delete`
  - `grant_not_asked`
- Emits: `FactsRequired`
- To: `Superseded`

### `DeleteNeedsGrantRevoked`
- From: `Revoked`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `delete`
  - `grant_not_asked`
- Emits: `FactsRequired`
- To: `Revoked`

### `DeleteNeedsGrantSpent`
- From: `Spent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `delete`
  - `grant_not_asked`
- Emits: `FactsRequired`
- To: `Spent`

### `WithdrawNotGranted`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `terms_allow`
  - `grant_not_granted`
- Emits: `InputRefused`
- To: `Ruled`

### `DeleteNotGrantedSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `delete`
  - `grant_not_granted`
- Emits: `InputRefused`
- To: `Superseded`

### `DeleteNotGrantedRevoked`
- From: `Revoked`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `delete`
  - `grant_not_granted`
- Emits: `InputRefused`
- To: `Revoked`

### `DeleteNotGrantedSpent`
- From: `Spent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `delete`
  - `grant_not_granted`
- Emits: `InputRefused`
- To: `Spent`

### `WithdrawGrantNotKnown`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `terms_allow`
  - `grant_not_known`
- Emits: `InputRefused`
- To: `Ruled`

### `DeleteGrantNotKnownSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `delete`
  - `grant_not_known`
- Emits: `InputRefused`
- To: `Superseded`

### `DeleteGrantNotKnownRevoked`
- From: `Revoked`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `delete`
  - `grant_not_known`
- Emits: `InputRefused`
- To: `Revoked`

### `DeleteGrantNotKnownSpent`
- From: `Spent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `delete`
  - `grant_not_known`
- Emits: `InputRefused`
- To: `Spent`

### `Revoke`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `granted`
  - `revoke`
- Emits: `RulingMoved`
- To: `Revoked`

### `Spend`
- From: `Ruled`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `granted`
  - `spend`
  - `spendable`
- Emits: `RulingMoved`
- To: `Spent`

### `Delete`
- From: `Ruled`, `Superseded`, `Revoked`, `Spent`
- On: `Withdraw`(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
- Guards:
  - `decider`
  - `this_version`
  - `original_decider`
  - `within_the_bound_scope`
  - `granted`
  - `delete`
- Emits: `RulingMoved`
- To: `Deleted`

## Coverage
### Code Anchors
- `work_ruling_lifecycle` (machine `WorkRulingLifecycleMachine`): `crates/meerkat-workgraph/src/machines/work_ruling_lifecycle.rs` — WorkRulingLifecycleMachine owns one proposal of the responsibility register and the ruling on it: who may propose and answer (every party that takes part), who may rule (the decider the host bound, and nobody else), at which version of the responsibility and in which phase; that a ruling needs the proposal within the decider's bound scope, its exceptions within the affected work, a replaced ruling that is operative and covered, and the host's answer about the decider's grant, asked last and by name; and that a replaced ruling moves to superseded and stays in the register. The original decider, still bound and granted at the version named, may revoke, spend an eligible approval or soft-delete a record while preserving every earlier step. Every input carries what the shell read as raw facts

### Scenarios
- `work_ruling_propose_and_answer` — work_ruling_lifecycle_machine.rs::a_party_that_takes_part_proposes_and_answers_and_an_answer_decides_nothing lets the responsible party, the decider, a consulted and an informed participant propose and answer at the responsibility's version; refuses an unbound service, a party that takes no part (as if there were no responsibility) and another version, in that order and in every phase; refuses a proposal about work that is not under the responsibility; answers a proposal on an existing record as no input; refuses an answer where no proposal stands and where it was ruled on; and leaves the proposal as it is at every answer
- `work_ruling_rule` — work_ruling_lifecycle_machine.rs::only_the_decider_rules_within_its_scope_on_the_hosts_grant refuses the responsible party and a consulted or an informed participant as not the decider in every phase and whatever the other facts are, before the version, the proposal and the host; then refuses another version, a missing proposal and one that was ruled on; then a proposal outside the decider's bound scope, an exception about work the proposal does not affect, a replaced ruling that is not operative and one the proposal does not cover in scope and affected work (replacement_too_narrow), in that order; asks for the host's grant by name only when all of that holds and a host answers; refuses on no host, on a grant not given and on a grant not known; and moves a proposal to ruled only on a grant given, recording whether the ruling replaced another; every_input_in_every_phase_is_total_and_only_moves_where_intended checks the same for every input in every admitted state
- `work_ruling_supersede` — work_ruling_lifecycle_machine.rs::a_replaced_ruling_moves_to_superseded_and_nowhere_else moves an operative ruling of the same responsibility to superseded, keeping what the record holds; refuses the replacement of a record that is absent, only proposed, already superseded or of another responsibility as a ruling that is not operative; and a superseded record takes no proposal, no answer and no ruling
- `work_ruling_withdraw` — work_ruling_lifecycle_machine.rs::every_input_in_every_phase_is_total_and_only_moves_where_intended checks original and current decider, version, scope, eligibility and grant in every phase. Revocation and spend require an operative ruling. Soft deletion retains each earlier outcome and cannot be undone
