//! Focused behavioural tests for the canonical
//! `WorkResponsibilityLifecycleMachine`.
//!
//! The machine is record-scoped: every test drives ONE responsibility of
//! the responsibility register. It reads no store and no host: each input
//! carries what the shell read as raw facts, and the machine decides.
//!
//! [`every_input_in_every_phase_is_total_and_only_moves_where_intended`]
//! drives every input over its whole domain against every state the
//! invariants admit (up to the third version) and compares the answer with
//! a decision ladder written out here, independently of the arms.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use meerkat_machine_schema::catalog::dsl::work_responsibility_lifecycle::{
    WorkResponsibilityActorRelation, WorkResponsibilityFactsNeeded, WorkResponsibilityGrantAnswer,
    WorkResponsibilityLifecycleEffect, WorkResponsibilityLifecycleInput,
    WorkResponsibilityLifecycleInvalid, WorkResponsibilityLifecycleMachineAuthority,
    WorkResponsibilityLifecycleMachineMutator, WorkResponsibilityLifecycleMachineState,
    WorkResponsibilityLifecyclePhase, WorkResponsibilityLifecycleRefusal,
    WorkResponsibilityPartyKind, WorkResponsibilitySeatAnswer, WorkResponsibilityStandingAnswer,
    WorkResponsibilitySuccessionAnswer, WorkResponsibilitySuccessionUse,
};

type Authority = WorkResponsibilityLifecycleMachineAuthority;
type Input = WorkResponsibilityLifecycleInput;
type Effect = WorkResponsibilityLifecycleEffect;
type Phase = WorkResponsibilityLifecyclePhase;
type State = WorkResponsibilityLifecycleMachineState;
type Refusal = WorkResponsibilityLifecycleRefusal;
type Invalid = WorkResponsibilityLifecycleInvalid;
type Facts = WorkResponsibilityFactsNeeded;
type Relation = WorkResponsibilityActorRelation;
type Kind = WorkResponsibilityPartyKind;
type Seat = WorkResponsibilitySeatAnswer;
type Grant = WorkResponsibilityGrantAnswer;
type Succession = WorkResponsibilitySuccessionAnswer;
type Use = WorkResponsibilitySuccessionUse;
type Standing = WorkResponsibilityStandingAnswer;

const RELATIONS: [Relation; 4] = [
    Relation::Unbound,
    Relation::Responsible,
    Relation::Participant,
    Relation::Neither,
];
const KINDS: [Kind; 3] = [Kind::Principal, Kind::Member, Kind::Counterpart];
const SEATS: [Seat; 4] = [
    Seat::NotAsked,
    Seat::Seated,
    Seat::NotSeated,
    Seat::NotKnown,
];
const GRANTS: [Grant; 4] = [
    Grant::NotAsked,
    Grant::Granted,
    Grant::NotGranted,
    Grant::NotKnown,
];
const SUCCESSIONS: [Succession; 5] = [
    Succession::NotAsked,
    Succession::Succeeds,
    Succession::DoesNotSucceed,
    Succession::NotKnown,
    Succession::Used,
];
const USES: [Use; 5] = [
    Use::NotAsked,
    Use::Written,
    Use::Refused,
    Use::NotServed,
    Use::NotKnown,
];
const STANDINGS: [Standing; 4] = [
    Standing::NotAsked,
    Standing::Current,
    Standing::NotCurrent,
    Standing::NotKnown,
];
const BOOLS: [bool; 2] = [false, true];

/// What a move carries beside the new version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Carries {
    Nothing,
    DelegatedChild,
    Participant,
    Decider,
    TakeOver,
}

/// One typed answer, read from the effects of one input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// The record moved and stands at this version.
    Moved(u64, Carries),
    Refused(Refusal),
    Invalid(Invalid),
    Facts(Facts),
}

fn ask(authority: &mut Authority, input: Input) -> Answer {
    let effects = WorkResponsibilityLifecycleMachineMutator::apply(authority, input)
        .expect("every input resolves to an explicit typed transition")
        .into_effects();
    let mut moved = None;
    let mut carries = Vec::new();
    let mut others = Vec::new();
    for effect in &effects {
        match effect {
            Effect::ResponsibilityMoved { version } => {
                assert!(
                    moved.replace(*version).is_none(),
                    "one move at most: {effects:?}"
                );
            }
            Effect::DelegatedChildOpened => carries.push(Carries::DelegatedChild),
            Effect::ParticipantNamed => carries.push(Carries::Participant),
            Effect::DeciderBound => carries.push(Carries::Decider),
            Effect::ResponsibilityTakenOver => carries.push(Carries::TakeOver),
            Effect::InputRefused { reason } => others.push(Answer::Refused(*reason)),
            Effect::InputInvalid { reason } => others.push(Answer::Invalid(*reason)),
            Effect::FactsRequired { facts } => others.push(Answer::Facts(*facts)),
        }
    }
    match (moved, carries.as_slice(), others.as_slice()) {
        (Some(version), [], []) => Answer::Moved(version, Carries::Nothing),
        (Some(version), [one], []) => Answer::Moved(version, *one),
        (None, [], [one]) => *one,
        _ => panic!("exactly one typed answer: {effects:?}"),
    }
}

fn held(version: u64) -> Authority {
    Authority::recover_from_state(State {
        lifecycle_phase: Phase::Held,
        version,
        decider_bound: false,
        delegated: false,
    })
    .expect("an admitted state")
}

/// The version of the standing responsibility in every test that names
/// none.
const VERSION: u64 = 2;

/// The facts about a designated party.
#[derive(Debug, Clone, Copy)]
struct Party {
    kind: Kind,
    host: bool,
    seat: Seat,
}

/// A mob member a host answers a seat for.
const SEATED_MEMBER: Party = Party {
    kind: Kind::Member,
    host: true,
    seat: Seat::Seated,
};

fn delegate(actor: Relation, party: Party) -> Input {
    Input::Delegate {
        actor,
        expected_version: VERSION,
        is_child: true,
        party_kind: party.kind,
        host_answers_installed: party.host,
        seat: party.seat,
        delegate_holds: true,
        child_free: true,
    }
}

fn name(actor: Relation, party: Party) -> Input {
    Input::Name {
        actor,
        expected_version: VERSION,
        party_kind: party.kind,
        host_answers_installed: party.host,
        seat: party.seat,
        already_named: false,
    }
}

fn bind(actor: Relation, party: Party, grant: Grant) -> Input {
    Input::BindDecider {
        actor,
        expected_version: VERSION,
        party_kind: party.kind,
        host_answers_installed: party.host,
        seat: party.seat,
        grant,
    }
}

/// An open by a bound member the host seats in its seat, holding the work.
fn open() -> Input {
    Input::Open {
        bound: true,
        actor_kind: Kind::Member,
        host_answers_installed: true,
        standing: Standing::Current,
        holds_work: true,
    }
}

/// `open()` with its facts changed.
fn open_with(change: impl FnOnce(&mut OpenFacts)) -> Input {
    let mut facts = OpenFacts {
        bound: true,
        actor_kind: Kind::Member,
        host: true,
        standing: Standing::Current,
        holds_work: true,
    };
    change(&mut facts);
    Input::Open {
        bound: facts.bound,
        actor_kind: facts.actor_kind,
        host_answers_installed: facts.host,
        standing: facts.standing,
        holds_work: facts.holds_work,
    }
}

/// The facts an open states.
struct OpenFacts {
    bound: bool,
    actor_kind: Kind,
    host: bool,
    standing: Standing,
    holds_work: bool,
}

/// A take-over at the version that stands, whose use the host answered as
/// written and on whose generation the register holds no take-over.
fn take_over(actor: Relation, succession: Succession) -> Input {
    take_over_on(actor, succession, Use::Written, false)
}

/// A take-over at the version that stands, with the host's answer to the
/// use and whether the register holds a take-over made on the generation.
fn take_over_on(
    actor: Relation,
    succession: Succession,
    succession_use: Use,
    generation_taken: bool,
) -> Input {
    Input::TakeOver {
        actor,
        actor_kind: Kind::Member,
        expected_version: VERSION,
        host_answers_installed: true,
        succession,
        succession_use,
        generation_taken,
    }
}

#[test]
fn a_responsibility_is_opened_by_the_party_that_holds_the_work_or_as_a_delegated_child() {
    let mut record = Authority::new();
    assert_eq!(
        record.state(),
        &State {
            lifecycle_phase: Phase::Absent,
            version: 0,
            decider_bound: false,
            delegated: false,
        }
    );
    // In the order of the checks, each fact answering while every fact
    // after it is against the open too: the bound actor, that it is of
    // this graph, its own seat as the host seats it now, then the work.
    let ladder: [(&dyn Fn(&mut OpenFacts), Answer); 8] = [
        (
            &|facts| {
                facts.bound = false;
                facts.actor_kind = Kind::Counterpart;
                facts.host = false;
                facts.standing = Standing::NotCurrent;
                facts.holds_work = false;
            },
            Answer::Refused(Refusal::ActorRequired),
        ),
        (
            &|facts| {
                facts.actor_kind = Kind::Counterpart;
                facts.host = false;
                facts.holds_work = false;
            },
            Answer::Invalid(Invalid::PartyOfAnotherGraph),
        ),
        (
            &|facts| {
                facts.host = false;
                facts.holds_work = false;
            },
            Answer::Refused(Refusal::AuthorityNotLive),
        ),
        (
            &|facts| {
                facts.standing = Standing::NotAsked;
                facts.holds_work = false;
            },
            Answer::Facts(Facts::ActorSeat),
        ),
        (
            &|facts| {
                facts.standing = Standing::NotCurrent;
                facts.holds_work = false;
            },
            // A seat of the same name that the host does not seat.
            Answer::Refused(Refusal::AuthorityNotLive),
        ),
        (
            &|facts| {
                facts.standing = Standing::NotKnown;
                facts.holds_work = false;
            },
            Answer::Refused(Refusal::AuthorityNotKnown),
        ),
        (
            &|facts| facts.holds_work = false,
            Answer::Refused(Refusal::WorkNotHeld),
        ),
        (
            // An owner that is no mob member has no seat: no host, no
            // answer, and it opens.
            &|facts| {
                facts.actor_kind = Kind::Principal;
                facts.host = false;
                facts.standing = Standing::NotAsked;
            },
            Answer::Moved(1, Carries::Nothing),
        ),
    ];
    for (change, expected) in ladder {
        let mut fresh = Authority::new();
        let input = open_with(change);
        assert_eq!(ask(&mut fresh, input.clone()), expected, "{input:?}");
        // The same checks answer on a responsibility that stands, up to
        // the one that says it stands.
        let mut standing = held(VERSION);
        let on_standing = match expected {
            Answer::Moved(..) => Answer::Refused(Refusal::ResponsibilityExists),
            other => other,
        };
        assert_eq!(ask(&mut standing, input), on_standing);
        assert_eq!(standing.state(), held(VERSION).state());
    }
    assert_eq!(record.state().lifecycle_phase, Phase::Absent);
    let open = open();
    assert_eq!(
        ask(&mut record, open.clone()),
        Answer::Moved(1, Carries::Nothing)
    );
    assert_eq!(
        record.state(),
        &State {
            lifecycle_phase: Phase::Held,
            version: 1,
            decider_bound: false,
            delegated: false,
        }
    );
    // One responsibility stands for a piece of work.
    assert_eq!(
        ask(&mut record, open),
        Answer::Refused(Refusal::ResponsibilityExists)
    );
    assert_eq!(
        ask(&mut record, Input::OpenDelegated),
        Answer::Refused(Refusal::ResponsibilityExists)
    );
    assert_eq!(record.state().version, 1);

    // The child of a delegation is created marked as delegated.
    let mut child = Authority::new();
    assert_eq!(
        ask(&mut child, Input::OpenDelegated),
        Answer::Moved(1, Carries::Nothing)
    );
    assert_eq!(
        child.state(),
        &State {
            lifecycle_phase: Phase::Held,
            version: 1,
            decider_bound: false,
            delegated: true,
        }
    );
}

#[test]
fn only_the_responsible_party_delegates_names_and_records_the_decider() {
    let inputs: [(&str, Box<dyn Fn(Relation) -> Input>); 3] = [
        ("delegate", Box::new(|actor| delegate(actor, SEATED_MEMBER))),
        ("name", Box::new(|actor| name(actor, SEATED_MEMBER))),
        (
            "bind",
            Box::new(|actor| bind(actor, SEATED_MEMBER, Grant::Granted)),
        ),
    ];
    for (what, input) in &inputs {
        // No responsibility: whoever asks.
        for (actor, refused) in [
            (Relation::Unbound, Refusal::ActorRequired),
            (Relation::Neither, Refusal::ResponsibilityNotFound),
            (Relation::Responsible, Refusal::ResponsibilityNotFound),
            (Relation::Participant, Refusal::ResponsibilityNotFound),
        ] {
            assert_eq!(
                ask(&mut Authority::new(), input(actor)),
                Answer::Refused(refused),
                "{what} by {actor:?} on nothing"
            );
        }
        // A standing one: the party, then the version.
        let mut record = held(VERSION);
        let before = record.state().clone();
        for (actor, refused) in [
            (Relation::Unbound, Refusal::ActorRequired),
            (Relation::Neither, Refusal::ResponsibilityNotFound),
            (Relation::Participant, Refusal::NotResponsible),
        ] {
            assert_eq!(
                ask(&mut record, input(actor)),
                Answer::Refused(refused),
                "{what} by {actor:?}"
            );
        }
        assert_eq!(
            ask(&mut held(VERSION + 1), input(Relation::Responsible)),
            Answer::Refused(Refusal::StaleRegisterVersion),
            "{what} at another version"
        );
        assert_eq!(record.state(), &before);
    }

    // The named party is pinned before it is recorded, alike at the three
    // inputs.
    let pins: [(Party, Answer); 6] = [
        (
            Party {
                kind: Kind::Counterpart,
                host: true,
                seat: Seat::Seated,
            },
            Answer::Invalid(Invalid::PartyOfAnotherGraph),
        ),
        (
            Party {
                kind: Kind::Member,
                host: false,
                seat: Seat::Seated,
            },
            Answer::Refused(Refusal::AuthorityNotLive),
        ),
        (
            Party {
                kind: Kind::Member,
                host: true,
                seat: Seat::NotAsked,
            },
            Answer::Facts(Facts::PartySeat),
        ),
        (
            Party {
                kind: Kind::Member,
                host: true,
                seat: Seat::NotSeated,
            },
            Answer::Refused(Refusal::ParticipantNotSeated),
        ),
        (
            Party {
                kind: Kind::Member,
                host: true,
                seat: Seat::NotKnown,
            },
            Answer::Refused(Refusal::AuthorityNotKnown),
        ),
        (SEATED_MEMBER, Answer::Moved(VERSION + 1, Carries::Nothing)),
    ];
    for (party, expected) in pins {
        for (input, carries) in [
            (
                delegate(Relation::Responsible, party),
                Carries::DelegatedChild,
            ),
            (name(Relation::Responsible, party), Carries::Participant),
            (
                bind(Relation::Responsible, party, Grant::Granted),
                Carries::Decider,
            ),
        ] {
            let expected = match expected {
                Answer::Moved(version, _) => Answer::Moved(version, carries),
                other => other,
            };
            assert_eq!(
                ask(&mut held(VERSION), input.clone()),
                expected,
                "{input:?}"
            );
        }
    }

    // A delegation: the work is a part of this work, its holder is the
    // party it is delegated to, no responsibility stands for it.
    let with = |is_child, delegate_holds, child_free| Input::Delegate {
        actor: Relation::Responsible,
        expected_version: VERSION,
        is_child,
        party_kind: Kind::Principal,
        host_answers_installed: false,
        seat: Seat::NotAsked,
        delegate_holds,
        child_free,
    };
    assert_eq!(
        ask(&mut held(VERSION), with(false, false, false)),
        Answer::Refused(Refusal::NotAChild)
    );
    assert_eq!(
        ask(&mut held(VERSION), with(true, false, false)),
        Answer::Refused(Refusal::WorkNotHeld)
    );
    assert_eq!(
        ask(&mut held(VERSION), with(true, true, false)),
        Answer::Refused(Refusal::ResponsibilityExists)
    );
    let mut parent = held(VERSION);
    assert_eq!(
        ask(&mut parent, with(true, true, true)),
        Answer::Moved(VERSION + 1, Carries::DelegatedChild)
    );
    // The parent keeps everything but its version.
    assert_eq!(
        parent.state(),
        &State {
            lifecycle_phase: Phase::Held,
            version: VERSION + 1,
            decider_bound: false,
            delegated: false,
        }
    );
    // Work that is no part of this work is refused before the party is
    // looked at.
    assert_eq!(
        ask(
            &mut held(VERSION),
            Input::Delegate {
                actor: Relation::Responsible,
                expected_version: VERSION,
                is_child: false,
                party_kind: Kind::Counterpart,
                host_answers_installed: false,
                seat: Seat::NotAsked,
                delegate_holds: false,
                child_free: false,
            }
        ),
        Answer::Refused(Refusal::NotAChild)
    );

    // A participant is named once in a role.
    let principal = Party {
        kind: Kind::Principal,
        host: false,
        seat: Seat::NotAsked,
    };
    assert_eq!(
        ask(
            &mut held(VERSION),
            Input::Name {
                actor: Relation::Responsible,
                expected_version: VERSION,
                party_kind: Kind::Principal,
                host_answers_installed: false,
                seat: Seat::NotAsked,
                already_named: true,
            }
        ),
        Answer::Refused(Refusal::ParticipantExists)
    );
    assert_eq!(
        ask(&mut held(VERSION), name(Relation::Responsible, principal)),
        Answer::Moved(VERSION + 1, Carries::Participant)
    );

    // A decider is recorded on the host's grant answer and on nothing
    // else: a principal needs a host that answers too.
    assert_eq!(
        ask(
            &mut held(VERSION),
            bind(Relation::Responsible, principal, Grant::Granted)
        ),
        Answer::Refused(Refusal::AuthorityNotLive)
    );
    for (grant, expected) in [
        (Grant::NotAsked, Answer::Facts(Facts::DecisionGrant)),
        (
            Grant::NotGranted,
            Answer::Refused(Refusal::AuthorityNotLive),
        ),
        (Grant::NotKnown, Answer::Refused(Refusal::AuthorityNotKnown)),
        (Grant::Granted, Answer::Moved(VERSION + 1, Carries::Decider)),
    ] {
        let mut record = held(VERSION);
        assert_eq!(
            ask(
                &mut record,
                bind(Relation::Responsible, SEATED_MEMBER, grant)
            ),
            expected
        );
        assert_eq!(
            record.state().decider_bound,
            grant == Grant::Granted,
            "{grant:?}"
        );
    }
}

#[test]
fn only_the_member_the_host_seated_takes_over() {
    assert_eq!(
        ask(
            &mut Authority::new(),
            take_over(Relation::Unbound, Succession::Succeeds)
        ),
        Answer::Refused(Refusal::ActorRequired)
    );
    // Where no responsibility stands nobody succeeds: the answer a party
    // that does not succeed gets, whatever the host would say.
    for actor in [
        Relation::Neither,
        Relation::Participant,
        Relation::Responsible,
    ] {
        for succession in SUCCESSIONS {
            assert_eq!(
                ask(&mut Authority::new(), take_over(actor, succession)),
                Answer::Refused(Refusal::NotTheSuccessor)
            );
        }
    }
    // The other side of an exchange is no party of the register, whether
    // a responsibility stands or not and whatever the host answers.
    for phase_held in BOOLS {
        let mut record = if phase_held {
            held(VERSION)
        } else {
            Authority::new()
        };
        let before = record.state().clone();
        assert_eq!(
            ask(
                &mut record,
                Input::TakeOver {
                    actor: Relation::Neither,
                    actor_kind: Kind::Counterpart,
                    expected_version: VERSION,
                    host_answers_installed: true,
                    succession: Succession::Succeeds,
                    succession_use: Use::Written,
                    generation_taken: false,
                }
            ),
            Answer::Invalid(Invalid::PartyOfAnotherGraph)
        );
        assert_eq!(record.state(), &before);
    }
    let mut record = held(VERSION);
    let before = record.state().clone();
    assert_eq!(
        ask(
            &mut record,
            take_over(Relation::Unbound, Succession::Succeeds)
        ),
        Answer::Refused(Refusal::ActorRequired)
    );
    // The responsible party does not take its own responsibility over.
    assert_eq!(
        ask(
            &mut record,
            take_over(Relation::Responsible, Succession::Succeeds)
        ),
        Answer::Refused(Refusal::NotTheSuccessor)
    );
    for actor in [Relation::Neither, Relation::Participant] {
        // No host answers: nobody succeeds.
        assert_eq!(
            ask(
                &mut record,
                Input::TakeOver {
                    actor,
                    actor_kind: Kind::Member,
                    expected_version: VERSION,
                    host_answers_installed: false,
                    succession: Succession::Succeeds,
                    succession_use: Use::Written,
                    generation_taken: false,
                }
            ),
            Answer::Refused(Refusal::NotTheSuccessor)
        );
        for (succession, expected) in [
            (Succession::NotAsked, Answer::Facts(Facts::Succession)),
            (
                Succession::DoesNotSucceed,
                Answer::Refused(Refusal::NotTheSuccessor),
            ),
            (
                Succession::NotKnown,
                Answer::Refused(Refusal::AuthorityNotKnown),
            ),
        ] {
            assert_eq!(ask(&mut record, take_over(actor, succession)), expected);
        }
        // The version is looked at only for the party that succeeds, on a
        // row in force or on a used one: a party that does not succeed is
        // not told that it moved. At another version no use is asked,
        // whatever the host would answer to one.
        for succession in [
            Succession::DoesNotSucceed,
            Succession::Succeeds,
            Succession::Used,
        ] {
            for succession_use in USES {
                for generation_taken in BOOLS {
                    let stale = Input::TakeOver {
                        actor,
                        actor_kind: Kind::Principal,
                        expected_version: VERSION + 1,
                        host_answers_installed: true,
                        succession,
                        succession_use,
                        generation_taken,
                    };
                    let expected = if succession == Succession::DoesNotSucceed {
                        Refusal::NotTheSuccessor
                    } else {
                        Refusal::StaleRegisterVersion
                    };
                    assert_eq!(ask(&mut record, stale), Answer::Refused(expected));
                }
            }
        }
        // The party succeeds at the version that stands: the use of the
        // succession is asked by name, and nothing is taken over unless
        // the host answers that it is written. What the register holds of
        // the generation is not read on a row in force.
        for generation_taken in BOOLS {
            for (succession_use, expected) in [
                (Use::NotAsked, Answer::Facts(Facts::SuccessionUse)),
                (Use::Refused, Answer::Refused(Refusal::AuthorityNotLive)),
                (Use::NotServed, Answer::Refused(Refusal::AuthorityNotLive)),
                (Use::NotKnown, Answer::Refused(Refusal::AuthorityNotKnown)),
            ] {
                assert_eq!(
                    ask(
                        &mut record,
                        take_over_on(
                            actor,
                            Succession::Succeeds,
                            succession_use,
                            generation_taken
                        )
                    ),
                    expected,
                    "{succession_use:?}"
                );
            }
        }
        // A used row on which the register holds a take-over is spent,
        // whatever the host would answer to a use.
        for succession_use in USES {
            assert_eq!(
                ask(
                    &mut record,
                    take_over_on(actor, Succession::Used, succession_use, true)
                ),
                Answer::Refused(Refusal::NotTheSuccessor),
                "{succession_use:?}"
            );
        }
        assert_eq!(record.state(), &before);
        let mut taken = held(VERSION);
        assert_eq!(
            ask(&mut taken, take_over(actor, Succession::Succeeds)),
            Answer::Moved(VERSION + 1, Carries::TakeOver)
        );
        // A used row on which the register holds no take-over: the use
        // was written for a take-over that was never made. It is made now,
        // and no second use is asked.
        for succession_use in USES {
            let mut completed = held(VERSION);
            assert_eq!(
                ask(
                    &mut completed,
                    take_over_on(actor, Succession::Used, succession_use, false)
                ),
                Answer::Moved(VERSION + 1, Carries::TakeOver),
                "{succession_use:?}"
            );
        }
    }
}

#[test]
fn a_committed_proposal_step_takes_the_next_version() {
    assert_eq!(
        ask(&mut Authority::new(), Input::RecordProposalStep),
        Answer::Invalid(Invalid::NoResponsibilityToAdvance)
    );
    let mut record = held(VERSION);
    for step in 1..=3 {
        assert_eq!(
            ask(&mut record, Input::RecordProposalStep),
            Answer::Moved(VERSION + step, Carries::Nothing)
        );
    }
    assert_eq!(
        record.state(),
        &State {
            lifecycle_phase: Phase::Held,
            version: VERSION + 3,
            decider_bound: false,
            delegated: false,
        }
    );
}

#[test]
fn a_record_that_is_no_state_is_refused() {
    // No responsibility holds nothing.
    for (version, decider_bound, delegated) in
        [(1, false, false), (0, true, false), (0, false, true)]
    {
        assert!(
            Authority::recover_from_state(State {
                lifecycle_phase: Phase::Absent,
                version,
                decider_bound,
                delegated,
            })
            .is_err()
        );
    }
    // A responsibility that stands was opened.
    assert!(
        Authority::recover_from_state(State {
            lifecycle_phase: Phase::Held,
            version: 0,
            decider_bound: false,
            delegated: false,
        })
        .is_err()
    );
}

/// Every state the invariants admit, up to the third version.
fn admitted_states() -> Vec<State> {
    let mut states = Vec::new();
    for phase in [Phase::Absent, Phase::Held] {
        for version in 0..=3 {
            for decider_bound in BOOLS {
                for delegated in BOOLS {
                    let state = State {
                        lifecycle_phase: phase,
                        version,
                        decider_bound,
                        delegated,
                    };
                    if Authority::recover_from_state(state.clone()).is_ok() {
                        states.push(state);
                    }
                }
            }
        }
    }
    states
}

/// Every input, over the whole domain of every fact; a version is one of
/// `0..=3`, so it meets every admitted state's version and another one.
fn every_input() -> Vec<Input> {
    let mut inputs = vec![Input::OpenDelegated, Input::RecordProposalStep];
    for bound in BOOLS {
        for actor_kind in KINDS {
            for host_answers_installed in BOOLS {
                for standing in STANDINGS {
                    for holds_work in BOOLS {
                        inputs.push(Input::Open {
                            bound,
                            actor_kind,
                            host_answers_installed,
                            standing,
                            holds_work,
                        });
                    }
                }
            }
        }
    }
    for actor in RELATIONS {
        for expected_version in 0..=3 {
            for host_answers_installed in BOOLS {
                for succession in SUCCESSIONS {
                    for succession_use in USES {
                        for generation_taken in BOOLS {
                            for actor_kind in KINDS {
                                inputs.push(Input::TakeOver {
                                    actor,
                                    actor_kind,
                                    expected_version,
                                    host_answers_installed,
                                    succession,
                                    succession_use,
                                    generation_taken,
                                });
                            }
                        }
                    }
                }
                for party_kind in KINDS {
                    for seat in SEATS {
                        for flag in BOOLS {
                            inputs.push(Input::Name {
                                actor,
                                expected_version,
                                party_kind,
                                host_answers_installed,
                                seat,
                                already_named: flag,
                            });
                            for is_child in BOOLS {
                                for child_free in BOOLS {
                                    inputs.push(Input::Delegate {
                                        actor,
                                        expected_version,
                                        is_child,
                                        party_kind,
                                        host_answers_installed,
                                        seat,
                                        delegate_holds: flag,
                                        child_free,
                                    });
                                }
                            }
                        }
                        for grant in GRANTS {
                            inputs.push(Input::BindDecider {
                                actor,
                                expected_version,
                                party_kind,
                                host_answers_installed,
                                seat,
                                grant,
                            });
                        }
                    }
                }
            }
        }
    }
    inputs
}

/// The checks every input of the responsible party makes first: `Some`
/// where one of them refuses.
fn responsible_at_version(state: &State, actor: Relation, expected: u64) -> Option<Answer> {
    match actor {
        Relation::Unbound => return Some(Answer::Refused(Refusal::ActorRequired)),
        Relation::Neither => return Some(Answer::Refused(Refusal::ResponsibilityNotFound)),
        Relation::Responsible | Relation::Participant => {}
    }
    if state.lifecycle_phase == Phase::Absent {
        return Some(Answer::Refused(Refusal::ResponsibilityNotFound));
    }
    if actor == Relation::Participant {
        return Some(Answer::Refused(Refusal::NotResponsible));
    }
    (expected != state.version).then_some(Answer::Refused(Refusal::StaleRegisterVersion))
}

/// The pin of a designated party: `Some` where it is not pinned.
fn pinned(kind: Kind, host: bool, seat: Seat) -> Option<Answer> {
    match kind {
        Kind::Counterpart => Some(Answer::Invalid(Invalid::PartyOfAnotherGraph)),
        Kind::Principal => None,
        Kind::Member if !host => Some(Answer::Refused(Refusal::AuthorityNotLive)),
        Kind::Member => match seat {
            Seat::NotAsked => Some(Answer::Facts(Facts::PartySeat)),
            Seat::NotSeated => Some(Answer::Refused(Refusal::ParticipantNotSeated)),
            Seat::NotKnown => Some(Answer::Refused(Refusal::AuthorityNotKnown)),
            Seat::Seated => None,
        },
    }
}

/// What the machine is to answer, written as the ladder of checks and
/// independently of the arms.
fn expected(state: &State, input: &Input) -> Answer {
    let absent = state.lifecycle_phase == Phase::Absent;
    let next = state.version + 1;
    match *input {
        Input::Open {
            bound,
            actor_kind,
            host_answers_installed,
            standing,
            holds_work,
        } => {
            if !bound {
                return Answer::Refused(Refusal::ActorRequired);
            }
            match actor_kind {
                Kind::Counterpart => return Answer::Invalid(Invalid::PartyOfAnotherGraph),
                Kind::Principal => {}
                Kind::Member if !host_answers_installed => {
                    return Answer::Refused(Refusal::AuthorityNotLive);
                }
                Kind::Member => match standing {
                    Standing::NotAsked => return Answer::Facts(Facts::ActorSeat),
                    Standing::NotCurrent => return Answer::Refused(Refusal::AuthorityNotLive),
                    Standing::NotKnown => return Answer::Refused(Refusal::AuthorityNotKnown),
                    Standing::Current => {}
                },
            }
            if !holds_work {
                Answer::Refused(Refusal::WorkNotHeld)
            } else if absent {
                Answer::Moved(1, Carries::Nothing)
            } else {
                Answer::Refused(Refusal::ResponsibilityExists)
            }
        }
        Input::OpenDelegated => {
            if absent {
                Answer::Moved(1, Carries::Nothing)
            } else {
                Answer::Refused(Refusal::ResponsibilityExists)
            }
        }
        Input::Delegate {
            actor,
            expected_version,
            is_child,
            party_kind,
            host_answers_installed,
            seat,
            delegate_holds,
            child_free,
        } => {
            if let Some(refused) = responsible_at_version(state, actor, expected_version) {
                return refused;
            }
            if !is_child {
                return Answer::Refused(Refusal::NotAChild);
            }
            if let Some(not_pinned) = pinned(party_kind, host_answers_installed, seat) {
                return not_pinned;
            }
            if !delegate_holds {
                Answer::Refused(Refusal::WorkNotHeld)
            } else if !child_free {
                Answer::Refused(Refusal::ResponsibilityExists)
            } else {
                Answer::Moved(next, Carries::DelegatedChild)
            }
        }
        Input::Name {
            actor,
            expected_version,
            party_kind,
            host_answers_installed,
            seat,
            already_named,
        } => {
            if let Some(refused) = responsible_at_version(state, actor, expected_version) {
                return refused;
            }
            if let Some(not_pinned) = pinned(party_kind, host_answers_installed, seat) {
                return not_pinned;
            }
            if already_named {
                Answer::Refused(Refusal::ParticipantExists)
            } else {
                Answer::Moved(next, Carries::Participant)
            }
        }
        Input::BindDecider {
            actor,
            expected_version,
            party_kind,
            host_answers_installed,
            seat,
            grant,
        } => {
            if let Some(refused) = responsible_at_version(state, actor, expected_version) {
                return refused;
            }
            if let Some(not_pinned) = pinned(party_kind, host_answers_installed, seat) {
                return not_pinned;
            }
            if !host_answers_installed {
                return Answer::Refused(Refusal::AuthorityNotLive);
            }
            match grant {
                Grant::NotAsked => Answer::Facts(Facts::DecisionGrant),
                Grant::NotGranted => Answer::Refused(Refusal::AuthorityNotLive),
                Grant::NotKnown => Answer::Refused(Refusal::AuthorityNotKnown),
                Grant::Granted => Answer::Moved(next, Carries::Decider),
            }
        }
        Input::TakeOver {
            actor,
            actor_kind,
            expected_version,
            host_answers_installed,
            succession,
            succession_use,
            generation_taken,
        } => {
            if actor == Relation::Unbound {
                return Answer::Refused(Refusal::ActorRequired);
            }
            if actor_kind == Kind::Counterpart {
                return Answer::Invalid(Invalid::PartyOfAnotherGraph);
            }
            if absent || actor == Relation::Responsible || !host_answers_installed {
                return Answer::Refused(Refusal::NotTheSuccessor);
            }
            match succession {
                Succession::NotAsked => Answer::Facts(Facts::Succession),
                Succession::DoesNotSucceed => Answer::Refused(Refusal::NotTheSuccessor),
                Succession::NotKnown => Answer::Refused(Refusal::AuthorityNotKnown),
                Succession::Succeeds | Succession::Used if expected_version != state.version => {
                    Answer::Refused(Refusal::StaleRegisterVersion)
                }
                Succession::Succeeds => match succession_use {
                    Use::NotAsked => Answer::Facts(Facts::SuccessionUse),
                    Use::Refused | Use::NotServed => Answer::Refused(Refusal::AuthorityNotLive),
                    Use::NotKnown => Answer::Refused(Refusal::AuthorityNotKnown),
                    Use::Written => Answer::Moved(next, Carries::TakeOver),
                },
                Succession::Used if generation_taken => Answer::Refused(Refusal::NotTheSuccessor),
                Succession::Used => Answer::Moved(next, Carries::TakeOver),
            }
        }
        Input::RecordProposalStep => {
            if absent {
                Answer::Invalid(Invalid::NoResponsibilityToAdvance)
            } else {
                Answer::Moved(next, Carries::Nothing)
            }
        }
    }
}

#[test]
fn every_input_in_every_phase_is_total_and_only_moves_where_intended() {
    let states = admitted_states();
    // Absent, and a standing responsibility at three versions, with or
    // without a decider, delegated or not.
    assert_eq!(states.len(), 1 + 3 * 2 * 2);
    let inputs = every_input();
    assert_eq!(
        inputs.len(),
        2 + 2 * 3 * 2 * 4 * 2 + 4 * 4 * 2 * (5 * 5 * 2 * 3 + 3 * 4 * (2 + 2 * 2 * 2 + 4))
    );
    let mut moves = 0_usize;
    for state in &states {
        for input in &inputs {
            let mut record = Authority::recover_from_state(state.clone()).expect("admitted");
            let got = ask(&mut record, input.clone());
            assert_eq!(got, expected(state, input), "{state:?} {input:?}");
            let after = record.state();
            match got {
                Answer::Moved(version, carries) => {
                    moves += 1;
                    assert_eq!(after.lifecycle_phase, Phase::Held);
                    assert_eq!(after.version, version);
                    assert_eq!(version, state.version + 1, "one version at a move");
                    // Only the binding of a decider records one, and only
                    // the creation as a delegated child marks it.
                    assert_eq!(
                        after.decider_bound,
                        state.decider_bound || carries == Carries::Decider
                    );
                    assert_eq!(
                        after.delegated,
                        state.delegated || matches!(input, Input::OpenDelegated)
                    );
                }
                Answer::Refused(_) | Answer::Invalid(_) | Answer::Facts(_) => {
                    assert_eq!(after, state, "nothing moved: {input:?}");
                }
            }
            Authority::recover_from_state(after.clone()).expect("an admitted state after");
        }
    }
    assert!(moves > 0);
}
