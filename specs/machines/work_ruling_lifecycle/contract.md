# WorkRulingLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::work_ruling_lifecycle`

## State
- Phase enum: `Absent | Proposed | Ruled | Superseded`
- `replaced_another`: `Bool`

## Inputs
- `Propose`(actor: WorkRulingActorRelation, expected_version: u64, responsibility_version: u64, affects_under: Bool)
- `Answer`(actor: WorkRulingActorRelation, expected_version: u64, responsibility_version: u64)
- `Rule`(actor: WorkRulingActorRelation, expected_version: u64, responsibility_version: u64, scope_within_binding: Bool, exceptions_within: Bool, replaces: WorkRulingReplaced, replacement_covers: Bool, host_answers_installed: Bool, grant: WorkRulingGrantAnswer)
- `Supersede`(of_this_responsibility: Bool)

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

## Coverage
### Code Anchors
- `work_ruling_lifecycle` (machine `WorkRulingLifecycleMachine`): `crates/meerkat-workgraph/src/machines/work_ruling_lifecycle.rs` — WorkRulingLifecycleMachine owns one proposal of the responsibility register and the ruling on it: who may propose and answer (every party that takes part), who may rule (the decider the host bound, and nobody else), at which version of the responsibility and in which phase; that a ruling needs the proposal within the decider's bound scope, its exceptions within the affected work, a replaced ruling that is operative and covered, and the host's answer about the decider's grant, asked last and by name; and that a replaced ruling moves to superseded and stays in the register. Every input carries what the shell read as raw facts

### Scenarios
- `work_ruling_propose_and_answer` — work_ruling_lifecycle_machine.rs::a_party_that_takes_part_proposes_and_answers_and_an_answer_decides_nothing lets the responsible party, the decider, a consulted and an informed participant propose and answer at the responsibility's version; refuses an unbound service, a party that takes no part (as if there were no responsibility) and another version, in that order and in every phase; refuses a proposal about work that is not under the responsibility; answers a proposal on an existing record as no input; refuses an answer where no proposal stands and where it was ruled on; and leaves the proposal as it is at every answer
- `work_ruling_rule` — work_ruling_lifecycle_machine.rs::only_the_decider_rules_within_its_scope_on_the_hosts_grant refuses the responsible party and a consulted or an informed participant as not the decider in every phase and whatever the other facts are, before the version, the proposal and the host; then refuses another version, a missing proposal and one that was ruled on; then a proposal outside the decider's bound scope, an exception about work the proposal does not affect, a replaced ruling that is not operative and one the proposal does not cover in scope and affected work (replacement_too_narrow), in that order; asks for the host's grant by name only when all of that holds and a host answers; refuses on no host, on a grant not given and on a grant not known; and moves a proposal to ruled only on a grant given, recording whether the ruling replaced another; every_input_in_every_phase_is_total_and_only_moves_where_intended checks the same for every input in every admitted state
- `work_ruling_supersede` — work_ruling_lifecycle_machine.rs::a_replaced_ruling_moves_to_superseded_and_nowhere_else moves an operative ruling of the same responsibility to superseded, keeping what the record holds; refuses the replacement of a record that is absent, only proposed, already superseded or of another responsibility as a ruling that is not operative; and a superseded record takes no proposal, no answer and no ruling
