//! Focused behavioural tests for the canonical `WorkRulingLifecycleMachine`.
//!
//! The machine is record-scoped: every test drives ONE proposal of the
//! responsibility register and the ruling on it. It reads no store and no
//! host: each input carries what the shell read as raw facts, and the
//! machine decides.
//!
//! [`every_input_in_every_phase_is_total_and_only_moves_where_intended`]
//! drives every input over its whole domain against every state the
//! invariant admits and compares the answer with a decision ladder written
//! out here, independently of the arms.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use meerkat_machine_schema::catalog::dsl::work_ruling_lifecycle::{
    WorkRulingActorRelation, WorkRulingFactsNeeded, WorkRulingGrantAnswer,
    WorkRulingLifecycleEffect, WorkRulingLifecycleInput, WorkRulingLifecycleInvalid,
    WorkRulingLifecycleMachineAuthority, WorkRulingLifecycleMachineMutator,
    WorkRulingLifecycleMachineState, WorkRulingLifecyclePhase, WorkRulingLifecycleRefusal,
    WorkRulingReplaced, WorkRulingWithdrawal as Action,
};

type Authority = WorkRulingLifecycleMachineAuthority;
type Input = WorkRulingLifecycleInput;
type Effect = WorkRulingLifecycleEffect;
type Phase = WorkRulingLifecyclePhase;
type State = WorkRulingLifecycleMachineState;
type Refusal = WorkRulingLifecycleRefusal;
type Invalid = WorkRulingLifecycleInvalid;
type Relation = WorkRulingActorRelation;
type Replaced = WorkRulingReplaced;
type Grant = WorkRulingGrantAnswer;

const PHASES: [Phase; 7] = [
    Phase::Absent,
    Phase::Proposed,
    Phase::Ruled,
    Phase::Superseded,
    Phase::Revoked,
    Phase::Spent,
    Phase::Deleted,
];
const RELATIONS: [Relation; 6] = [
    Relation::Unbound,
    Relation::Responsible,
    Relation::Decider,
    Relation::Consulted,
    Relation::Informed,
    Relation::Neither,
];
const PARTIES: [Relation; 4] = [
    Relation::Responsible,
    Relation::Decider,
    Relation::Consulted,
    Relation::Informed,
];
const NOT_DECIDERS: [Relation; 3] = [
    Relation::Responsible,
    Relation::Consulted,
    Relation::Informed,
];
const REPLACED: [Replaced; 3] = [
    Replaced::Nothing,
    Replaced::Operative,
    Replaced::NotOperative,
];
const GRANTS: [Grant; 4] = [
    Grant::NotAsked,
    Grant::Granted,
    Grant::NotGranted,
    Grant::NotKnown,
];
const BOOLS: [bool; 2] = [false, true];

/// The responsibility's version in every test that names none.
const VERSION: u64 = 4;

/// One typed answer, read from the effects of one input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// The record moved to this phase; `true` where the ruling replaced
    /// another.
    Moved(Phase, bool),
    /// An answer was recorded and nothing moved.
    Answered,
    Refused(Refusal),
    Invalid(Invalid),
    Facts(WorkRulingFactsNeeded),
}

fn ask(authority: &mut Authority, input: Input) -> Answer {
    let effects = WorkRulingLifecycleMachineMutator::apply(authority, input)
        .expect("every input resolves to an explicit typed transition")
        .into_effects();
    let mut moved = None;
    let mut replaced = false;
    let mut others = Vec::new();
    for effect in &effects {
        match effect {
            Effect::RulingMoved { to } => {
                assert!(
                    moved.replace(*to).is_none(),
                    "one move at most: {effects:?}"
                );
            }
            Effect::ReplacedRulingSuperseded => {
                assert!(!replaced, "one replacement at most: {effects:?}");
                replaced = true;
            }
            Effect::AnswerRecorded => others.push(Answer::Answered),
            Effect::InputRefused { reason } => others.push(Answer::Refused(*reason)),
            Effect::InputInvalid { reason } => others.push(Answer::Invalid(*reason)),
            Effect::FactsRequired { facts } => others.push(Answer::Facts(*facts)),
        }
    }
    match (moved, others.as_slice()) {
        (Some(to), []) => Answer::Moved(to, replaced),
        (None, [one]) => {
            assert!(!replaced, "a replacement only with a move: {effects:?}");
            *one
        }
        _ => panic!("exactly one typed answer: {effects:?}"),
    }
}

fn at(phase: Phase) -> Authority {
    Authority::recover_from_state(State {
        lifecycle_phase: phase,
        replaced_another: false,
    })
    .expect("an admitted state")
}

fn propose(actor: Relation) -> Input {
    Input::Propose {
        actor,
        expected_version: VERSION,
        responsibility_version: VERSION,
        affects_under: true,
    }
}

fn answer(actor: Relation) -> Input {
    Input::Answer {
        actor,
        expected_version: VERSION,
        responsibility_version: VERSION,
    }
}

/// A ruling by `actor` with every fact in its favour: within the bound
/// scope, exceptions about affected work, nothing replaced, a host that
/// answers and a grant given.
fn rule(actor: Relation) -> Input {
    Input::Rule {
        actor,
        expected_version: VERSION,
        responsibility_version: VERSION,
        scope_within_binding: true,
        exceptions_within: true,
        replaces: Replaced::Nothing,
        replacement_covers: false,
        host_answers_installed: true,
        grant: Grant::Granted,
    }
}

/// `input` with one fact of a ruling changed.
fn ruling_with(input: Input, change: impl FnOnce(&mut RuleFacts)) -> Input {
    let Input::Rule {
        actor,
        expected_version,
        responsibility_version,
        scope_within_binding,
        exceptions_within,
        replaces,
        replacement_covers,
        host_answers_installed,
        grant,
    } = input
    else {
        panic!("a ruling: {input:?}");
    };
    let mut facts = RuleFacts {
        actor,
        expected_version,
        responsibility_version,
        scope_within_binding,
        exceptions_within,
        replaces,
        replacement_covers,
        host_answers_installed,
        grant,
    };
    change(&mut facts);
    facts.input()
}

/// The facts a ruling states.
#[derive(Debug, Clone, Copy)]
struct RuleFacts {
    actor: Relation,
    expected_version: u64,
    responsibility_version: u64,
    scope_within_binding: bool,
    exceptions_within: bool,
    replaces: Replaced,
    replacement_covers: bool,
    host_answers_installed: bool,
    grant: Grant,
}

impl RuleFacts {
    fn input(self) -> Input {
        Input::Rule {
            actor: self.actor,
            expected_version: self.expected_version,
            responsibility_version: self.responsibility_version,
            scope_within_binding: self.scope_within_binding,
            exceptions_within: self.exceptions_within,
            replaces: self.replaces,
            replacement_covers: self.replacement_covers,
            host_answers_installed: self.host_answers_installed,
            grant: self.grant,
        }
    }
}

#[test]
fn a_new_record_is_absent_and_replaced_nothing() {
    assert_eq!(
        Authority::new().state(),
        &State {
            lifecycle_phase: Phase::Absent,
            replaced_another: false,
        }
    );
}

#[test]
fn a_party_that_takes_part_proposes_and_answers_and_an_answer_decides_nothing() {
    for actor in PARTIES {
        let mut record = Authority::new();
        assert_eq!(
            ask(&mut record, propose(actor)),
            Answer::Moved(Phase::Proposed, false),
            "{actor:?} proposes"
        );
        // Every party answers, and the proposal stays as it is.
        for voice in PARTIES {
            let before = record.state().clone();
            assert_eq!(ask(&mut record, answer(voice)), Answer::Answered);
            assert_eq!(record.state(), &before, "{voice:?}'s answer moved nothing");
        }
    }

    // The party, then the version, in every phase.
    for phase in PHASES {
        for input in [propose, answer] {
            let mut record = at(phase);
            let before = record.state().clone();
            assert_eq!(
                ask(&mut record, input(Relation::Unbound)),
                Answer::Refused(Refusal::ActorRequired)
            );
            assert_eq!(
                ask(&mut record, input(Relation::Neither)),
                Answer::Refused(Refusal::ResponsibilityNotFound)
            );
            assert_eq!(record.state(), &before);
        }
        for actor in PARTIES {
            let mut record = at(phase);
            let before = record.state().clone();
            for stale in [
                Input::Propose {
                    actor,
                    expected_version: VERSION - 1,
                    responsibility_version: VERSION,
                    // Even about work elsewhere: the version answers first.
                    affects_under: false,
                },
                Input::Answer {
                    actor,
                    expected_version: VERSION + 1,
                    responsibility_version: VERSION,
                },
            ] {
                assert_eq!(
                    ask(&mut record, stale),
                    Answer::Refused(Refusal::StaleRegisterVersion)
                );
            }
            assert_eq!(record.state(), &before);
        }
    }

    for actor in PARTIES {
        // A proposal about work that is not under the responsibility.
        let mut record = Authority::new();
        assert_eq!(
            ask(
                &mut record,
                Input::Propose {
                    actor,
                    expected_version: VERSION,
                    responsibility_version: VERSION,
                    affects_under: false,
                }
            ),
            Answer::Refused(Refusal::WorkNotUnderResponsibility)
        );
        assert_eq!(record.state().lifecycle_phase, Phase::Absent);
        // No proposal to answer.
        assert_eq!(
            ask(&mut record, answer(actor)),
            Answer::Refused(Refusal::ProposalNotFound)
        );
        // A proposal creates its record: it is no input of an existing one.
        for phase in [
            Phase::Proposed,
            Phase::Ruled,
            Phase::Superseded,
            Phase::Revoked,
            Phase::Spent,
            Phase::Deleted,
        ] {
            let mut record = at(phase);
            assert_eq!(
                ask(&mut record, propose(actor)),
                Answer::Invalid(Invalid::ProposalAlreadyMade)
            );
            assert_eq!(record.state().lifecycle_phase, phase);
        }
        // A proposal that was ruled on takes no answer.
        for phase in [
            Phase::Ruled,
            Phase::Superseded,
            Phase::Revoked,
            Phase::Spent,
            Phase::Deleted,
        ] {
            let mut record = at(phase);
            assert_eq!(
                ask(&mut record, answer(actor)),
                Answer::Refused(Refusal::ProposalNotOpen)
            );
            assert_eq!(record.state().lifecycle_phase, phase);
        }
    }
}

#[test]
fn only_the_decider_rules_within_its_scope_on_the_hosts_grant() {
    // Who rules comes first: in every phase, at any version and whatever
    // the other facts are, a party that is not the decider is told so.
    for phase in PHASES {
        for actor in NOT_DECIDERS {
            for expected_version in [VERSION, VERSION + 1] {
                for grant in GRANTS {
                    let mut record = at(phase);
                    let before = record.state().clone();
                    let input = ruling_with(rule(actor), |facts| {
                        facts.expected_version = expected_version;
                        facts.grant = grant;
                    });
                    assert_eq!(
                        ask(&mut record, input),
                        Answer::Refused(Refusal::NotTheDecider),
                        "{actor:?} in {phase:?}"
                    );
                    assert_eq!(record.state(), &before);
                }
            }
        }
        let mut record = at(phase);
        assert_eq!(
            ask(&mut record, rule(Relation::Unbound)),
            Answer::Refused(Refusal::ActorRequired)
        );
        assert_eq!(
            ask(&mut record, rule(Relation::Neither)),
            Answer::Refused(Refusal::ResponsibilityNotFound)
        );
        // The decider, at another version.
        assert_eq!(
            ask(
                &mut record,
                ruling_with(rule(Relation::Decider), |facts| {
                    facts.expected_version = VERSION + 1;
                    facts.scope_within_binding = false;
                })
            ),
            Answer::Refused(Refusal::StaleRegisterVersion)
        );
        assert_eq!(record.state().lifecycle_phase, phase);
    }

    // The proposal's state.
    assert_eq!(
        ask(&mut Authority::new(), rule(Relation::Decider)),
        Answer::Refused(Refusal::ProposalNotFound)
    );
    for phase in [
        Phase::Ruled,
        Phase::Superseded,
        Phase::Revoked,
        Phase::Spent,
        Phase::Deleted,
    ] {
        assert_eq!(
            ask(&mut at(phase), rule(Relation::Decider)),
            Answer::Refused(Refusal::ProposalNotOpen)
        );
    }

    // On an open proposal, in the order of the checks: each fact answers
    // while every fact after it is against the ruling too.
    let all_wrong = ruling_with(rule(Relation::Decider), |facts| {
        facts.scope_within_binding = false;
        facts.exceptions_within = false;
        facts.replaces = Replaced::NotOperative;
        facts.host_answers_installed = false;
        facts.grant = Grant::NotGranted;
    });
    let refusals: [(&dyn Fn(&mut RuleFacts), Answer); 9] = [
        (&|_| {}, Answer::Refused(Refusal::OutsideDeciderScope)),
        (
            &|facts| facts.scope_within_binding = true,
            Answer::Refused(Refusal::WorkNotUnderResponsibility),
        ),
        (
            &|facts| facts.exceptions_within = true,
            Answer::Refused(Refusal::RulingNotOperative),
        ),
        (
            &|facts| facts.replaces = Replaced::Operative,
            // The proposal does not cover the replaced ruling.
            Answer::Refused(Refusal::ReplacementTooNarrow),
        ),
        (
            &|facts| facts.replacement_covers = true,
            // No host answers.
            Answer::Refused(Refusal::AuthorityNotLive),
        ),
        (
            &|facts| {
                facts.host_answers_installed = true;
                facts.grant = Grant::NotAsked;
            },
            Answer::Facts(WorkRulingFactsNeeded::DecisionGrant),
        ),
        (
            &|facts| facts.grant = Grant::NotGranted,
            Answer::Refused(Refusal::AuthorityNotLive),
        ),
        (
            &|facts| facts.grant = Grant::NotKnown,
            Answer::Refused(Refusal::AuthorityNotKnown),
        ),
        (
            &|facts| facts.grant = Grant::Granted,
            Answer::Moved(Phase::Ruled, true),
        ),
    ];
    let mut input = all_wrong;
    for (change, expected) in refusals {
        input = ruling_with(input, change);
        let mut record = at(Phase::Proposed);
        assert_eq!(ask(&mut record, input.clone()), expected, "{input:?}");
        match expected {
            Answer::Moved(to, replaced) => {
                assert_eq!(
                    record.state(),
                    &State {
                        lifecycle_phase: to,
                        replaced_another: replaced,
                    }
                );
            }
            _ => assert_eq!(record.state(), at(Phase::Proposed).state()),
        }
    }

    // A first ruling replaces nothing, and says so.
    let mut record = at(Phase::Proposed);
    assert_eq!(
        ask(&mut record, rule(Relation::Decider)),
        Answer::Moved(Phase::Ruled, false)
    );
    assert_eq!(
        record.state(),
        &State {
            lifecycle_phase: Phase::Ruled,
            replaced_another: false,
        }
    );
    // Whether a replacement covers means nothing where none is named.
    assert_eq!(
        ask(
            &mut at(Phase::Proposed),
            ruling_with(rule(Relation::Decider), |facts| facts.replacement_covers =
                true)
        ),
        Answer::Moved(Phase::Ruled, false)
    );
    // The grant is asked for only once a host answers: without one, a
    // grant that was somehow given changes nothing.
    assert_eq!(
        ask(
            &mut at(Phase::Proposed),
            ruling_with(rule(Relation::Decider), |facts| facts
                .host_answers_installed =
                false)
        ),
        Answer::Refused(Refusal::AuthorityNotLive)
    );
}

#[test]
fn a_replaced_ruling_moves_to_superseded_and_nowhere_else() {
    for replaced_another in BOOLS {
        let mut record = Authority::recover_from_state(State {
            lifecycle_phase: Phase::Ruled,
            replaced_another,
        })
        .expect("a ruled record");
        // A ruling of another responsibility does not replace it.
        assert_eq!(
            ask(
                &mut record,
                Input::Supersede {
                    of_this_responsibility: false
                }
            ),
            Answer::Refused(Refusal::RulingNotOperative)
        );
        assert_eq!(record.state().lifecycle_phase, Phase::Ruled);
        assert_eq!(
            ask(
                &mut record,
                Input::Supersede {
                    of_this_responsibility: true
                }
            ),
            Answer::Moved(Phase::Superseded, false)
        );
        // What the record holds is kept.
        assert_eq!(
            record.state(),
            &State {
                lifecycle_phase: Phase::Superseded,
                replaced_another,
            }
        );
        // It is replaced once.
        let before = record.state().clone();
        for of_this_responsibility in BOOLS {
            assert_eq!(
                ask(
                    &mut record,
                    Input::Supersede {
                        of_this_responsibility
                    }
                ),
                Answer::Refused(Refusal::RulingNotOperative)
            );
        }
        // And takes no proposal, no answer and no ruling.
        assert_eq!(
            ask(&mut record, propose(Relation::Responsible)),
            Answer::Invalid(Invalid::ProposalAlreadyMade)
        );
        assert_eq!(
            ask(&mut record, answer(Relation::Consulted)),
            Answer::Refused(Refusal::ProposalNotOpen)
        );
        assert_eq!(
            ask(&mut record, rule(Relation::Decider)),
            Answer::Refused(Refusal::ProposalNotOpen)
        );
        assert_eq!(record.state(), &before);
    }
    // Nothing that is not ruled is replaced.
    for phase in [Phase::Absent, Phase::Proposed] {
        for of_this_responsibility in BOOLS {
            let mut record = at(phase);
            assert_eq!(
                ask(
                    &mut record,
                    Input::Supersede {
                        of_this_responsibility
                    }
                ),
                Answer::Refused(Refusal::RulingNotOperative)
            );
            assert_eq!(record.state().lifecycle_phase, phase);
        }
    }
}

#[test]
fn a_record_that_replaced_before_it_was_ruled_is_no_state() {
    for phase in [Phase::Absent, Phase::Proposed] {
        assert!(
            Authority::recover_from_state(State {
                lifecycle_phase: phase,
                replaced_another: true,
            })
            .is_err(),
            "{phase:?} replaced nothing"
        );
    }
}

/// Every state the invariant admits.
fn admitted_states() -> Vec<State> {
    let mut states = Vec::new();
    for phase in PHASES {
        for replaced_another in BOOLS {
            let state = State {
                lifecycle_phase: phase,
                replaced_another,
            };
            if Authority::recover_from_state(state.clone()).is_ok() {
                states.push(state);
            }
        }
    }
    states
}

/// Every input, over the whole domain of every fact. A version is one of
/// three values, so the two versions meet equal and unequal.
fn every_input() -> Vec<Input> {
    let mut inputs = Vec::new();
    for actor in RELATIONS {
        for expected_version in 0..3 {
            for responsibility_version in 0..3 {
                for affects_under in BOOLS {
                    inputs.push(Input::Propose {
                        actor,
                        expected_version,
                        responsibility_version,
                        affects_under,
                    });
                }
                inputs.push(Input::Answer {
                    actor,
                    expected_version,
                    responsibility_version,
                });
                for scope_within_binding in BOOLS {
                    for original_decider in BOOLS {
                        for action in [Action::Revoke, Action::Spend, Action::Delete] {
                            for spendable in BOOLS {
                                for grant in GRANTS {
                                    inputs.push(Input::Withdraw {
                                        actor,
                                        expected_version,
                                        responsibility_version,
                                        original_decider,
                                        scope_within_binding,
                                        action,
                                        spendable,
                                        grant,
                                    });
                                }
                            }
                        }
                    }
                    for exceptions_within in BOOLS {
                        for replaces in REPLACED {
                            for replacement_covers in BOOLS {
                                for host_answers_installed in BOOLS {
                                    for grant in GRANTS {
                                        inputs.push(Input::Rule {
                                            actor,
                                            expected_version,
                                            responsibility_version,
                                            scope_within_binding,
                                            exceptions_within,
                                            replaces,
                                            replacement_covers,
                                            host_answers_installed,
                                            grant,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    for of_this_responsibility in BOOLS {
        inputs.push(Input::Supersede {
            of_this_responsibility,
        });
    }
    inputs
}

/// The party and the version, which every input of a party answers first:
/// `Some` where one of them refuses.
fn party_and_version(actor: Relation, expected: u64, current: u64) -> Option<Answer> {
    match actor {
        Relation::Unbound => Some(Answer::Refused(Refusal::ActorRequired)),
        Relation::Neither => Some(Answer::Refused(Refusal::ResponsibilityNotFound)),
        _ if expected != current => Some(Answer::Refused(Refusal::StaleRegisterVersion)),
        _ => None,
    }
}

/// What the machine is to answer, written as the ladder of checks and
/// independently of the arms.
fn expected(state: &State, input: &Input) -> Answer {
    let phase = state.lifecycle_phase;
    match *input {
        Input::Propose {
            actor,
            expected_version,
            responsibility_version,
            affects_under,
        } => {
            if let Some(refused) =
                party_and_version(actor, expected_version, responsibility_version)
            {
                return refused;
            }
            if phase != Phase::Absent {
                return Answer::Invalid(Invalid::ProposalAlreadyMade);
            }
            if !affects_under {
                return Answer::Refused(Refusal::WorkNotUnderResponsibility);
            }
            Answer::Moved(Phase::Proposed, false)
        }
        Input::Answer {
            actor,
            expected_version,
            responsibility_version,
        } => {
            if let Some(refused) =
                party_and_version(actor, expected_version, responsibility_version)
            {
                return refused;
            }
            match phase {
                Phase::Absent => Answer::Refused(Refusal::ProposalNotFound),
                Phase::Proposed => Answer::Answered,
                Phase::Ruled
                | Phase::Superseded
                | Phase::Revoked
                | Phase::Spent
                | Phase::Deleted => Answer::Refused(Refusal::ProposalNotOpen),
            }
        }
        Input::Rule {
            actor,
            expected_version,
            responsibility_version,
            scope_within_binding,
            exceptions_within,
            replaces,
            replacement_covers,
            host_answers_installed,
            grant,
        } => {
            match actor {
                Relation::Unbound => return Answer::Refused(Refusal::ActorRequired),
                Relation::Neither => return Answer::Refused(Refusal::ResponsibilityNotFound),
                Relation::Responsible | Relation::Consulted | Relation::Informed => {
                    return Answer::Refused(Refusal::NotTheDecider);
                }
                Relation::Decider => {}
            }
            if expected_version != responsibility_version {
                return Answer::Refused(Refusal::StaleRegisterVersion);
            }
            match phase {
                Phase::Absent => return Answer::Refused(Refusal::ProposalNotFound),
                Phase::Ruled
                | Phase::Superseded
                | Phase::Revoked
                | Phase::Spent
                | Phase::Deleted => {
                    return Answer::Refused(Refusal::ProposalNotOpen);
                }
                Phase::Proposed => {}
            }
            if !scope_within_binding {
                return Answer::Refused(Refusal::OutsideDeciderScope);
            }
            if !exceptions_within {
                return Answer::Refused(Refusal::WorkNotUnderResponsibility);
            }
            match replaces {
                Replaced::NotOperative => return Answer::Refused(Refusal::RulingNotOperative),
                Replaced::Operative if !replacement_covers => {
                    return Answer::Refused(Refusal::ReplacementTooNarrow);
                }
                Replaced::Operative | Replaced::Nothing => {}
            }
            if !host_answers_installed {
                return Answer::Refused(Refusal::AuthorityNotLive);
            }
            match grant {
                Grant::NotAsked => Answer::Facts(WorkRulingFactsNeeded::DecisionGrant),
                Grant::NotGranted => Answer::Refused(Refusal::AuthorityNotLive),
                Grant::NotKnown => Answer::Refused(Refusal::AuthorityNotKnown),
                Grant::Granted => Answer::Moved(Phase::Ruled, replaces == Replaced::Operative),
            }
        }
        Input::Withdraw {
            actor,
            expected_version,
            responsibility_version,
            original_decider,
            scope_within_binding,
            action,
            spendable,
            grant,
        } => {
            if NOT_DECIDERS.contains(&actor) {
                return Answer::Refused(Refusal::NotTheDecider);
            }
            if let Some(refused) =
                party_and_version(actor, expected_version, responsibility_version)
            {
                return refused;
            }
            if matches!(phase, Phase::Absent | Phase::Proposed | Phase::Deleted) {
                return Answer::Refused(Refusal::RulingNotOperative);
            }
            if !original_decider {
                return Answer::Refused(Refusal::NotTheDecider);
            }
            if !scope_within_binding {
                return Answer::Refused(Refusal::OutsideDeciderScope);
            }
            if (phase != Phase::Ruled && action != Action::Delete)
                || (action == Action::Spend && !spendable)
            {
                return Answer::Refused(Refusal::RulingNotOperative);
            }
            match grant {
                Grant::NotAsked => Answer::Facts(WorkRulingFactsNeeded::DecisionGrant),
                Grant::NotGranted => Answer::Refused(Refusal::AuthorityNotLive),
                Grant::NotKnown => Answer::Refused(Refusal::AuthorityNotKnown),
                Grant::Granted => Answer::Moved(
                    match action {
                        Action::Revoke => Phase::Revoked,
                        Action::Spend => Phase::Spent,
                        Action::Delete => Phase::Deleted,
                    },
                    false,
                ),
            }
        }
        Input::Supersede {
            of_this_responsibility,
        } => {
            if phase == Phase::Ruled && of_this_responsibility {
                Answer::Moved(Phase::Superseded, false)
            } else {
                Answer::Refused(Refusal::RulingNotOperative)
            }
        }
    }
}

#[test]
fn every_input_in_every_phase_is_total_and_only_moves_where_intended() {
    let states = admitted_states();
    // Absent and proposed replaced nothing; any ruled record may have.
    assert_eq!(states.len(), 12);
    let inputs = every_input();
    assert_eq!(
        inputs.len(),
        6 * 9 * (2 + 1 + 2 * 2 * 3 * 2 * 2 * 4 + 2 * 2 * 3 * 2 * 4) + 2
    );
    let mut moves = 0_usize;
    for state in &states {
        for input in &inputs {
            let mut record = Authority::recover_from_state(state.clone()).expect("admitted");
            let got = ask(&mut record, input.clone());
            assert_eq!(got, expected(state, input), "{state:?} {input:?}");
            let after = record.state();
            match got {
                Answer::Moved(to, replaced) => {
                    moves += 1;
                    assert_ne!(to, state.lifecycle_phase, "a move changes the phase");
                    assert_eq!(after.lifecycle_phase, to);
                    // A ruling records whether it replaced another; no
                    // other move touches that.
                    let expected_replaced = if to == Phase::Ruled {
                        replaced
                    } else {
                        state.replaced_another
                    };
                    assert_eq!(after.replaced_another, expected_replaced);
                    assert!(matches!(
                        (state.lifecycle_phase, to),
                        (Phase::Absent, Phase::Proposed)
                            | (Phase::Proposed, Phase::Ruled)
                            | (
                                Phase::Ruled,
                                Phase::Superseded | Phase::Revoked | Phase::Spent
                            )
                            | (
                                Phase::Ruled | Phase::Superseded | Phase::Revoked | Phase::Spent,
                                Phase::Deleted
                            )
                    ));
                }
                Answer::Answered | Answer::Refused(_) | Answer::Invalid(_) | Answer::Facts(_) => {
                    assert_eq!(after, state, "nothing moved: {input:?}");
                }
            }
            // What the machine leaves is a state of the machine.
            Authority::recover_from_state(after.clone()).expect("an admitted state after");
        }
    }
    // Absent: 4 parties x 3 equal versions x work under = 12 proposals.
    // Proposed: 3 equal versions x (first: 2 values of the unused fact,
    // replacing: 1) = 9 rulings. Ruled, twice (it replaced or not): 1.
    // Each ruled state also admits 3 equal versions x (2 revocations
    // independent of spendability + 1 eligible spend).
    // All 8 ruled, undeleted states allow deletion at 3 equal versions
    // regardless of the spendable flag.
    assert_eq!(moves, 12 + 9 + 2 + 2 * 3 * 3 + 8 * 3 * 2);
}
