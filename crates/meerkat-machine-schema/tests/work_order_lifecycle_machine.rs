//! Focused behavioural tests for the canonical `WorkOrderLifecycleMachine`.
//!
//! The machine is record-scoped: every test drives ONE work order. It reads
//! no clock, no store and no host: each input carries the clock reading, the
//! subject item as read and the host's answers as raw facts, and the machine
//! decides.
//!
//! [`every_input_in_every_phase_is_total_and_only_moves_where_intended`]
//! drives every input against every state the invariants admit and asserts
//! one typed answer of a known shape, a move only where one is intended, and
//! a state-identical answer everywhere else.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use meerkat_machine_schema::catalog::dsl::work_order_lifecycle::{
    WorkOrderAcceptorAnswer, WorkOrderActorRelation, WorkOrderApplyAnswer, WorkOrderCloseKind,
    WorkOrderFactsNeeded, WorkOrderItemPreconditions, WorkOrderLapseKind, WorkOrderLifecycleEffect,
    WorkOrderLifecycleInput, WorkOrderLifecycleInvalid, WorkOrderLifecycleMachineAuthority,
    WorkOrderLifecycleMachineMutator, WorkOrderLifecycleMachineState, WorkOrderLifecyclePhase,
    WorkOrderLifecycleRefusal, WorkOrderOfferedSubject, WorkOrderPartyKind, WorkOrderSeatEndAnswer,
    WorkOrderSeverCauseKind, WorkOrderStandingAnswer, WorkOrderStandingKind, WorkOrderStepKind,
    WorkOrderSubjectClaim, WorkOrderSubjectItem,
};

type Authority = WorkOrderLifecycleMachineAuthority;
type Input = WorkOrderLifecycleInput;
type Effect = WorkOrderLifecycleEffect;
type Phase = WorkOrderLifecyclePhase;
type State = WorkOrderLifecycleMachineState;
type Refusal = WorkOrderLifecycleRefusal;
type Invalid = WorkOrderLifecycleInvalid;
type Facts = WorkOrderFactsNeeded;
type Relation = WorkOrderActorRelation;
type Kind = WorkOrderPartyKind;
type Standing = WorkOrderStandingAnswer;
type Item = WorkOrderSubjectItem;
type Claim = WorkOrderSubjectClaim;
type Checks = WorkOrderItemPreconditions;

/// The clock reading of every test that names none.
const NOW: u64 = 5;

fn apply(authority: &mut Authority, input: Input) -> Vec<Effect> {
    WorkOrderLifecycleMachineMutator::apply(authority, input)
        .expect("every input resolves to an explicit typed transition")
        .into_effects()
}

/// One typed answer, read from the effects of one input.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answer {
    moved: Option<(Phase, WorkOrderStepKind, u64)>,
    lapse: Option<WorkOrderLapseKind>,
    refused: Option<Refusal>,
    invalid: Option<Invalid>,
    facts: Option<Facts>,
    standing: Option<WorkOrderStandingKind>,
    /// The cause a sever names beside its move.
    severed: Option<WorkOrderSeverCauseKind>,
}

fn answer(effects: &[Effect]) -> Answer {
    let mut answer = Answer {
        moved: None,
        lapse: None,
        refused: None,
        invalid: None,
        facts: None,
        standing: None,
        severed: None,
    };
    for effect in effects {
        match effect {
            Effect::OrderMoved { to, step, version } => {
                assert!(
                    answer.moved.replace((*to, *step, *version)).is_none(),
                    "one move at most: {effects:?}"
                );
            }
            Effect::LapseObserved { cause } => {
                assert!(
                    answer.lapse.replace(*cause).is_none(),
                    "one lapse cause at most: {effects:?}"
                );
            }
            Effect::InputRefused { reason } => {
                assert!(
                    answer.refused.replace(*reason).is_none(),
                    "one refusal at most: {effects:?}"
                );
            }
            Effect::InputInvalid { reason } => {
                assert!(
                    answer.invalid.replace(*reason).is_none(),
                    "one invalid answer at most: {effects:?}"
                );
            }
            Effect::FactsRequired { facts } => {
                assert!(
                    answer.facts.replace(*facts).is_none(),
                    "one request for facts at most: {effects:?}"
                );
            }
            Effect::StandingClassified { standing } => {
                assert!(
                    answer.standing.replace(*standing).is_none(),
                    "one standing at most: {effects:?}"
                );
            }
            Effect::SeverObserved { cause } => {
                assert!(
                    answer.severed.replace(*cause).is_none(),
                    "one sever cause at most: {effects:?}"
                );
            }
            // What the move does to the subject: read by `subject_acts`.
            Effect::CreateSubjectItem
            | Effect::ClaimSubjectItem { .. }
            | Effect::ReleaseSubjectItem { .. }
            | Effect::CloseSubjectItemCompleted { .. }
            | Effect::CloseSubjectItemFailed { .. }
            | Effect::CloseSubjectItemCancelled { .. }
            | Effect::StopSubjectAttention { .. } => {}
        }
    }
    answer
}

/// One act a move carries for the subject item of this graph or for the
/// attention bound to it, with the instant it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Create,
    /// The item revision the claim is applied at, and its instant.
    Claim(u64, u64),
    /// The item revision the release is applied at.
    Release(u64),
    /// The outcome, the item revision and the instant.
    Close(WorkOrderCloseKind, u64, u64),
    Stop(u64),
}

/// The subject's revision the inputs of these tests carry.
const REVISION: u64 = 7;

/// The subject acts among the effects of one input, in the order emitted.
fn subject_acts(effects: &[Effect]) -> Vec<Act> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::CreateSubjectItem => Some(Act::Create),
            Effect::ClaimSubjectItem {
                expected_revision,
                at_utc_ms,
            } => Some(Act::Claim(*expected_revision, *at_utc_ms)),
            Effect::ReleaseSubjectItem { expected_revision } => {
                Some(Act::Release(*expected_revision))
            }
            Effect::CloseSubjectItemCompleted {
                expected_revision,
                at_utc_ms,
            } => Some(Act::Close(
                WorkOrderCloseKind::Completed,
                *expected_revision,
                *at_utc_ms,
            )),
            Effect::CloseSubjectItemFailed {
                expected_revision,
                at_utc_ms,
            } => Some(Act::Close(
                WorkOrderCloseKind::Failed,
                *expected_revision,
                *at_utc_ms,
            )),
            Effect::CloseSubjectItemCancelled {
                expected_revision,
                at_utc_ms,
            } => Some(Act::Close(
                WorkOrderCloseKind::Cancelled,
                *expected_revision,
                *at_utc_ms,
            )),
            Effect::StopSubjectAttention { at_utc_ms } => Some(Act::Stop(*at_utc_ms)),
            Effect::OrderMoved { .. }
            | Effect::LapseObserved { .. }
            | Effect::InputRefused { .. }
            | Effect::InputInvalid { .. }
            | Effect::FactsRequired { .. }
            | Effect::StandingClassified { .. }
            | Effect::SeverObserved { .. } => None,
        })
        .collect()
}

fn moved(to: Phase, step: WorkOrderStepKind, version: u64) -> Answer {
    Answer {
        moved: Some((to, step, version)),
        lapse: None,
        refused: None,
        invalid: None,
        facts: None,
        standing: None,
        // A sever asked by a party is for the holder's ended seat.
        severed: (to == Phase::Severed).then_some(WorkOrderSeverCauseKind::PartySeatEnded),
    }
}

/// The host's sever moved the order: severed, for the withdrawn exchange.
fn severed_by_the_host(step: WorkOrderStepKind, version: u64) -> Answer {
    Answer {
        severed: Some(WorkOrderSeverCauseKind::ExchangeWithdrawn),
        ..moved(Phase::Severed, step, version)
    }
}

fn refused(reason: Refusal) -> Answer {
    Answer {
        moved: None,
        lapse: None,
        refused: Some(reason),
        invalid: None,
        facts: None,
        standing: None,
        severed: None,
    }
}

fn invalid(reason: Invalid) -> Answer {
    Answer {
        moved: None,
        lapse: None,
        refused: None,
        invalid: Some(reason),
        facts: None,
        standing: None,
        severed: None,
    }
}

fn needs(facts: Facts) -> Answer {
    Answer {
        moved: None,
        lapse: None,
        refused: None,
        invalid: None,
        facts: Some(facts),
        standing: None,
        severed: None,
    }
}

fn stands(standing: WorkOrderStandingKind) -> Answer {
    Answer {
        moved: None,
        lapse: None,
        refused: None,
        invalid: None,
        facts: None,
        standing: Some(standing),
        severed: None,
    }
}

fn ask(authority: &mut Authority, input: Input) -> Answer {
    answer(&apply(authority, input))
}

/// An order of `offerer` to `acceptor` in `phase`, at the version that phase
/// has, with the stated offer time `expires`.
fn order(phase: Phase, offerer: Kind, acceptor: Kind, expires: Option<u64>) -> Authority {
    let version = match phase {
        Phase::Absent => 0,
        Phase::Offered => 1,
        Phase::Accepted
        | Phase::Declined
        | Phase::Withdrawn
        | Phase::Superseded
        | Phase::Expired => 2,
        Phase::Closed | Phase::Lapsed | Phase::Severed => 3,
    };
    Authority::recover_from_state(State {
        lifecycle_phase: phase,
        version,
        offer_expires_at_utc_ms: expires,
        offerer_kind: offerer,
        acceptor_kind: acceptor,
        take_back_requested: false,
    })
    .expect("a state the invariants admit")
}

/// An offer by a bound principal to another principal, with no stated time:
/// the offer that stands on nothing. Each test changes what it probes.
#[derive(Clone, Copy)]
struct Offer {
    offerer_bound: bool,
    offerer_kind: Kind,
    acceptor_is_offerer: bool,
    now_utc_ms: u64,
    offer_expires_at_utc_ms: Option<u64>,
    host_answers_installed: bool,
    store_holds_steps: bool,
    offerer_standing: Standing,
    acceptor_kind: Kind,
    acceptor_answer: WorkOrderAcceptorAnswer,
    acceptor_apply: WorkOrderApplyAnswer,
    item_preconditions: Checks,
}

impl Offer {
    fn plain() -> Self {
        Self {
            offerer_bound: true,
            offerer_kind: Kind::Principal,
            acceptor_is_offerer: false,
            now_utc_ms: NOW,
            offer_expires_at_utc_ms: None,
            host_answers_installed: true,
            store_holds_steps: true,
            offerer_standing: Standing::NotAsked,
            acceptor_kind: Kind::Principal,
            acceptor_answer: WorkOrderAcceptorAnswer::NotAsked,
            acceptor_apply: WorkOrderApplyAnswer::NotAsked,
            // The offerer's own checks were run and hold: each test of the
            // acceptor's stage probes what stands behind them.
            item_preconditions: Checks::Hold,
        }
    }

    fn input(self) -> Input {
        Input::Offer {
            offerer_bound: self.offerer_bound,
            offerer_kind: self.offerer_kind,
            acceptor_is_offerer: self.acceptor_is_offerer,
            now_utc_ms: self.now_utc_ms,
            offer_expires_at_utc_ms: self.offer_expires_at_utc_ms,
            host_answers_installed: self.host_answers_installed,
            store_holds_steps: self.store_holds_steps,
            offerer_standing: self.offerer_standing,
            acceptor_kind: self.acceptor_kind,
            acceptor_answer: self.acceptor_answer,
            acceptor_apply: self.acceptor_apply,
            item_preconditions: self.item_preconditions,
        }
    }

    fn ask(self) -> Answer {
        ask(&mut Authority::new(), self.input())
    }
}

fn accept(actor: Relation, expected_version: u64, acceptor: Standing, offerer: Standing) -> Input {
    Input::Accept {
        actor,
        expected_version,
        now_utc_ms: NOW,
        host_answers_installed: true,
        store_holds_steps: true,
        acceptor_standing: acceptor,
        offerer_standing: offerer,
        offered_subject: WorkOrderOfferedSubject::Proposed,
        subject_revision: REVISION,
        item_preconditions: WorkOrderItemPreconditions::Hold,
    }
}

/// The subject as a holder that holds it: in progress under the holder's
/// claim, with no lease.
#[derive(Clone, Copy)]
struct Subject {
    item: Item,
    claim: Claim,
    lease: Option<u64>,
}

impl Subject {
    const HELD: Self = Self {
        item: Item::InProgress,
        claim: Claim::Holder,
        lease: None,
    };
    const NOT_READ: Self = Self {
        item: Item::NotRead,
        claim: Claim::NoClaim,
        lease: None,
    };
}

fn close(actor: Relation, expected_version: u64, subject: Subject, standing: Standing) -> Input {
    Input::Close {
        actor,
        expected_version,
        now_utc_ms: NOW,
        subject_item: subject.item,
        subject_claim: subject.claim,
        claim_lease_expires_at_utc_ms: subject.lease,
        host_answers_installed: true,
        store_holds_steps: true,
        holder_standing: standing,
        outcome: WorkOrderCloseKind::Completed,
        subject_revision: REVISION,
        item_preconditions: WorkOrderItemPreconditions::Hold,
    }
}

/// A sever by the offerer, a principal, at the accepted order's version.
#[derive(Clone, Copy)]
struct Sever {
    actor: Relation,
    actor_kind: Kind,
    operator_mark: bool,
    expected_version: u64,
    subject: Subject,
    host_answers_installed: bool,
    store_holds_steps: bool,
    holder_seat_end: WorkOrderSeatEndAnswer,
    asker_standing: Standing,
}

impl Sever {
    fn by_offerer() -> Self {
        Self {
            actor: Relation::Offerer,
            actor_kind: Kind::Principal,
            operator_mark: false,
            expected_version: 2,
            subject: Subject::HELD,
            host_answers_installed: true,
            store_holds_steps: true,
            holder_seat_end: WorkOrderSeatEndAnswer::NotAsked,
            asker_standing: Standing::NotAsked,
        }
    }

    fn input(self) -> Input {
        Input::Sever {
            actor: self.actor,
            actor_kind: self.actor_kind,
            operator_mark: self.operator_mark,
            expected_version: self.expected_version,
            now_utc_ms: NOW,
            subject_item: self.subject.item,
            subject_claim: self.subject.claim,
            claim_lease_expires_at_utc_ms: self.subject.lease,
            host_answers_installed: self.host_answers_installed,
            store_holds_steps: self.store_holds_steps,
            holder_seat_end: self.holder_seat_end,
            asker_standing: self.asker_standing,
            subject_revision: REVISION,
        }
    }
}

fn classify(now_utc_ms: u64, subject: Subject) -> Input {
    Input::ClassifyStanding {
        now_utc_ms,
        subject_item: subject.item,
        subject_claim: subject.claim,
        claim_lease_expires_at_utc_ms: subject.lease,
    }
}

#[test]
fn every_refusal_is_one_existing_wire_code() {
    let codes: Vec<&str> = Refusal::ALL.iter().map(|refusal| refusal.code()).collect();
    assert_eq!(
        codes,
        [
            "actor_required",
            "not_intended_acceptor",
            "not_offerer",
            "stale_order_version",
            "order_state_mismatch",
            "offer_expired",
            "authority_not_live",
            "authority_fence_unsupported",
            "counterpart_decides",
            "order_not_found",
            "custody_stays_local",
        ]
    );
    let mut distinct = codes.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), codes.len(), "one code per refusal");
}

#[test]
fn an_offer_stands_on_the_offerers_standing_and_the_acceptors_answers() {
    // The offerer's own checks, in order, before anything about the acceptor.
    let unbound = Offer {
        offerer_bound: false,
        acceptor_is_offerer: true,
        offer_expires_at_utc_ms: Some(NOW),
        ..Offer::plain()
    };
    assert_eq!(unbound.ask(), refused(Refusal::ActorRequired));
    for (expires, out) in [
        (Some(NOW - 1), true),
        (Some(NOW), true),
        (Some(NOW + 1), false),
        (None, false),
    ] {
        let offer = Offer {
            offer_expires_at_utc_ms: expires,
            acceptor_is_offerer: true,
            ..Offer::plain()
        };
        let expected = if out {
            invalid(Invalid::OfferTimeAlreadyOut)
        } else {
            invalid(Invalid::OffererIsAcceptor)
        };
        assert_eq!(offer.ask(), expected, "stated time {expires:?}");
    }
    for offerer in [Kind::Member, Kind::Counterpart] {
        // A member or a counterpart offers on its own standing, and the
        // acceptor's side is not looked at before it holds: every probe
        // here offers to itself, with no answer about the acceptor.
        let offer = Offer {
            offerer_kind: offerer,
            acceptor_is_offerer: true,
            acceptor_kind: Kind::Member,
            ..Offer::plain()
        };
        assert_eq!(
            Offer {
                host_answers_installed: false,
                ..offer
            }
            .ask(),
            refused(Refusal::AuthorityNotLive)
        );
        assert_eq!(
            Offer {
                store_holds_steps: false,
                ..offer
            }
            .ask(),
            refused(Refusal::AuthorityFenceUnsupported)
        );
        assert_eq!(offer.ask(), needs(Facts::OffererStanding));
        for standing in [Standing::NoAnswer, Standing::Other] {
            assert_eq!(
                Offer {
                    offerer_standing: standing,
                    ..offer
                }
                .ask(),
                refused(Refusal::AuthorityNotLive)
            );
        }
        assert_eq!(
            Offer {
                offerer_standing: Standing::Pinned,
                ..offer
            }
            .ask(),
            invalid(Invalid::OffererIsAcceptor)
        );
    }

    // An owner that is no mob member is pinned as it is named: with no host
    // answers and a store that holds nothing.
    let to_principal = Offer {
        host_answers_installed: false,
        store_holds_steps: false,
        offer_expires_at_utc_ms: Some(NOW + 1),
        ..Offer::plain()
    };
    let mut authority = Authority::new();
    assert_eq!(
        ask(&mut authority, to_principal.input()),
        moved(Phase::Offered, WorkOrderStepKind::Offer, 1)
    );
    assert_eq!(
        authority.state(),
        &State {
            lifecycle_phase: Phase::Offered,
            version: 1,
            offer_expires_at_utc_ms: Some(NOW + 1),
            offerer_kind: Kind::Principal,
            acceptor_kind: Kind::Principal,
            take_back_requested: false,
        }
    );

    // A mob member: both answers, together, and one refusal for whatever is
    // wrong on its side.
    let to_member = Offer {
        acceptor_kind: Kind::Member,
        ..Offer::plain()
    };
    assert_eq!(
        Offer {
            host_answers_installed: false,
            ..to_member
        }
        .ask(),
        refused(Refusal::AuthorityNotLive)
    );
    assert_eq!(
        Offer {
            store_holds_steps: false,
            acceptor_answer: WorkOrderAcceptorAnswer::Present,
            acceptor_apply: WorkOrderApplyAnswer::AppliedToAnsweredSeat,
            ..to_member
        }
        .ask(),
        refused(Refusal::AuthorityFenceUnsupported),
        "a store that cannot hold refuses whatever the host would answer"
    );
    for (answer, apply) in [
        (
            WorkOrderAcceptorAnswer::NotAsked,
            WorkOrderApplyAnswer::NotAsked,
        ),
        (
            WorkOrderAcceptorAnswer::Present,
            WorkOrderApplyAnswer::NotAsked,
        ),
        (
            WorkOrderAcceptorAnswer::NotAsked,
            WorkOrderApplyAnswer::AppliedToAnsweredSeat,
        ),
        (
            WorkOrderAcceptorAnswer::Absent,
            WorkOrderApplyAnswer::NotAsked,
        ),
    ] {
        assert_eq!(
            Offer {
                acceptor_answer: answer,
                acceptor_apply: apply,
                ..to_member
            }
            .ask(),
            needs(Facts::AcceptorAnswers),
            "{answer:?} {apply:?}"
        );
    }
    for offerer in Kind::ALL {
        let from = Offer {
            offerer_kind: offerer,
            offerer_standing: Standing::Pinned,
            ..to_member
        };
        for apply in [
            WorkOrderApplyAnswer::NotDeclared,
            WorkOrderApplyAnswer::NotApplied,
            WorkOrderApplyAnswer::AppliedToAnsweredSeat,
            WorkOrderApplyAnswer::AppliedToAnotherSeat,
        ] {
            assert_eq!(
                Offer {
                    acceptor_answer: WorkOrderAcceptorAnswer::Absent,
                    acceptor_apply: apply,
                    ..from
                }
                .ask(),
                refused(Refusal::AuthorityNotLive),
                "no seat stands, {apply:?}"
            );
            let admitted = match apply {
                WorkOrderApplyAnswer::AppliedToAnsweredSeat => true,
                WorkOrderApplyAnswer::NotDeclared => offerer != Kind::Counterpart,
                _ => false,
            };
            let expected = if admitted {
                moved(Phase::Offered, WorkOrderStepKind::Offer, 1)
            } else {
                refused(Refusal::AuthorityNotLive)
            };
            assert_eq!(
                Offer {
                    acceptor_answer: WorkOrderAcceptorAnswer::Present,
                    acceptor_apply: apply,
                    ..from
                }
                .ask(),
                expected,
                "{offerer:?} offers to a seated member, {apply:?}"
            );
        }
    }

    // The other side of an exchange: its declaration, and no apply.
    let to_counterpart = Offer {
        acceptor_kind: Kind::Counterpart,
        acceptor_apply: WorkOrderApplyAnswer::NotApplied,
        ..Offer::plain()
    };
    assert_eq!(to_counterpart.ask(), needs(Facts::AcceptorAnswers));
    assert_eq!(
        Offer {
            acceptor_answer: WorkOrderAcceptorAnswer::Absent,
            ..to_counterpart
        }
        .ask(),
        refused(Refusal::AuthorityNotLive)
    );
    assert_eq!(
        Offer {
            acceptor_answer: WorkOrderAcceptorAnswer::Present,
            ..to_counterpart
        }
        .ask(),
        moved(Phase::Offered, WorkOrderStepKind::Offer, 1)
    );

    // An offer creates an order: on an order that exists it is no input.
    for phase in Phase::ALL {
        if phase == Phase::Absent {
            continue;
        }
        let mut existing = order(phase, Kind::Principal, Kind::Member, Some(1));
        let before = existing.state().clone();
        assert_eq!(
            ask(&mut existing, Offer::plain().input()),
            invalid(Invalid::OrderAlreadyOffered),
            "{phase:?}"
        );
        assert_eq!(existing.state(), &before);
    }
}

#[test]
fn one_decision_ends_an_offer_and_an_offer_past_its_time_expires_at_the_input_that_meets_it() {
    let offered = |acceptor: Kind| order(Phase::Offered, Kind::Principal, acceptor, Some(NOW + 1));

    // Who, then which version, then which phase.
    for (input, wrong_side) in [
        (
            accept(Relation::Offerer, 1, Standing::Pinned, Standing::Pinned),
            Refusal::NotIntendedAcceptor,
        ),
        (
            Input::Decline {
                actor: Relation::Offerer,
                expected_version: 1,
                now_utc_ms: NOW,
            },
            Refusal::NotIntendedAcceptor,
        ),
        (
            Input::Withdraw {
                actor: Relation::Acceptor,
                expected_version: 1,
                now_utc_ms: NOW,
            },
            Refusal::NotOfferer,
        ),
        (
            Input::Supersede {
                actor: Relation::Acceptor,
            },
            Refusal::NotOfferer,
        ),
    ] {
        assert_eq!(
            ask(&mut offered(Kind::Principal), input),
            refused(wrong_side)
        );
    }
    for actor in [Relation::Unbound, Relation::Neither] {
        let expected = if actor == Relation::Unbound {
            refused(Refusal::ActorRequired)
        } else {
            refused(Refusal::OrderNotFound)
        };
        // A stale version and a wrong phase tell such an actor nothing.
        for phase in [Phase::Offered, Phase::Declined] {
            let mut authority = order(phase, Kind::Principal, Kind::Principal, None);
            assert_eq!(
                ask(
                    &mut authority,
                    accept(actor, 9, Standing::Pinned, Standing::Pinned)
                ),
                expected
            );
        }
    }
    let stale = accept(Relation::Acceptor, 2, Standing::Pinned, Standing::Pinned);
    assert_eq!(
        ask(&mut offered(Kind::Principal), stale.clone()),
        refused(Refusal::StaleOrderVersion)
    );
    assert_eq!(
        ask(
            &mut order(Phase::Accepted, Kind::Principal, Kind::Principal, None),
            stale
        ),
        refused(Refusal::OrderStateMismatch),
        "an acceptance repeated at the accepted order's version"
    );

    // The accept stands on the acceptor's standing, then on a counterpart
    // offerer's; a principal offered to by a principal stands on nothing.
    let mut plain = offered(Kind::Principal);
    assert_eq!(
        ask(
            &mut plain,
            Input::Accept {
                actor: Relation::Acceptor,
                expected_version: 1,
                now_utc_ms: NOW,
                host_answers_installed: false,
                store_holds_steps: false,
                acceptor_standing: Standing::NotAsked,
                offerer_standing: Standing::NotAsked,
                offered_subject: WorkOrderOfferedSubject::Proposed,
                subject_revision: REVISION,
                item_preconditions: WorkOrderItemPreconditions::Hold,
            }
        ),
        moved(Phase::Accepted, WorkOrderStepKind::Decision, 2)
    );
    assert_eq!(plain.state().lifecycle_phase, Phase::Accepted);
    for acceptor in [Kind::Member, Kind::Counterpart] {
        let ask_accept = |standing: Standing| {
            ask(
                &mut offered(acceptor),
                accept(Relation::Acceptor, 1, standing, Standing::NotAsked),
            )
        };
        assert_eq!(
            ask_accept(Standing::NotAsked),
            needs(Facts::AcceptorStanding)
        );
        assert_eq!(
            ask_accept(Standing::NoAnswer),
            refused(Refusal::AuthorityNotLive)
        );
        assert_eq!(
            ask_accept(Standing::Other),
            refused(Refusal::AuthorityNotLive)
        );
        assert_eq!(
            ask_accept(Standing::Pinned),
            moved(Phase::Accepted, WorkOrderStepKind::Decision, 2)
        );
        for (host, store, expected) in [
            (false, true, Refusal::AuthorityNotLive),
            (false, false, Refusal::AuthorityNotLive),
            (true, false, Refusal::AuthorityFenceUnsupported),
        ] {
            assert_eq!(
                ask(
                    &mut offered(acceptor),
                    Input::Accept {
                        actor: Relation::Acceptor,
                        expected_version: 1,
                        now_utc_ms: NOW,
                        host_answers_installed: host,
                        store_holds_steps: store,
                        acceptor_standing: Standing::Pinned,
                        offerer_standing: Standing::Pinned,
                        offered_subject: WorkOrderOfferedSubject::Proposed,
                        subject_revision: REVISION,
                        item_preconditions: WorkOrderItemPreconditions::Hold,
                    }
                ),
                refused(expected)
            );
        }
    }
    let receiving_half = || order(Phase::Offered, Kind::Counterpart, Kind::Member, None);
    assert_eq!(
        ask(
            &mut receiving_half(),
            accept(Relation::Acceptor, 1, Standing::NotAsked, Standing::Pinned)
        ),
        needs(Facts::AcceptorStanding),
        "the acceptor's standing is asked first"
    );
    assert_eq!(
        ask(
            &mut receiving_half(),
            accept(Relation::Acceptor, 1, Standing::Pinned, Standing::NotAsked)
        ),
        needs(Facts::OffererStandingAtAccept)
    );
    assert_eq!(
        ask(
            &mut receiving_half(),
            accept(Relation::Acceptor, 1, Standing::Pinned, Standing::Other)
        ),
        refused(Refusal::AuthorityNotLive)
    );
    assert_eq!(
        ask(
            &mut receiving_half(),
            accept(Relation::Acceptor, 1, Standing::Pinned, Standing::Pinned)
        ),
        moved(Phase::Accepted, WorkOrderStepKind::Decision, 2)
    );

    // Decline, withdraw and replace only release.
    let decline = Input::Decline {
        actor: Relation::Acceptor,
        expected_version: 1,
        now_utc_ms: NOW,
    };
    let withdraw = Input::Withdraw {
        actor: Relation::Offerer,
        expected_version: 1,
        now_utc_ms: NOW,
    };
    let supersede = Input::Supersede {
        actor: Relation::Offerer,
    };
    assert_eq!(
        ask(&mut offered(Kind::Member), decline),
        moved(Phase::Declined, WorkOrderStepKind::Decision, 2)
    );
    assert_eq!(
        ask(&mut offered(Kind::Member), withdraw.clone()),
        moved(Phase::Withdrawn, WorkOrderStepKind::Decision, 2)
    );
    assert_eq!(
        ask(&mut offered(Kind::Member), supersede.clone()),
        moved(Phase::Superseded, WorkOrderStepKind::Decision, 2)
    );

    // An offer to the other side of an exchange is decided there. Its
    // offerer cannot withdraw it: its first withdraw is a request to take
    // it back, a step of its own that ends nothing (the take-back test
    // below), and it cannot be replaced or expired here.
    assert_eq!(
        ask(&mut offered(Kind::Counterpart), withdraw),
        moved(Phase::Offered, WorkOrderStepKind::TakeBack, 2)
    );
    assert_eq!(
        ask(&mut offered(Kind::Counterpart), supersede.clone()),
        refused(Refusal::CounterpartDecides)
    );
    assert_eq!(
        ask(
            &mut offered(Kind::Counterpart),
            Input::Expire {
                now_utc_ms: NOW + 9
            }
        ),
        refused(Refusal::CounterpartDecides)
    );

    // The offer's time: it stands until its stated instant and not at it.
    for (now, ran_out) in [(NOW, false), (NOW + 1, true), (NOW + 2, true)] {
        for input in [
            Input::Accept {
                actor: Relation::Acceptor,
                expected_version: 1,
                now_utc_ms: now,
                host_answers_installed: true,
                store_holds_steps: true,
                acceptor_standing: Standing::Pinned,
                offerer_standing: Standing::Pinned,
                offered_subject: WorkOrderOfferedSubject::Proposed,
                subject_revision: REVISION,
                item_preconditions: WorkOrderItemPreconditions::Hold,
            },
            Input::Decline {
                actor: Relation::Acceptor,
                expected_version: 1,
                now_utc_ms: now,
            },
            Input::Withdraw {
                actor: Relation::Offerer,
                expected_version: 1,
                now_utc_ms: now,
            },
        ] {
            let mut authority = offered(Kind::Member);
            let got = ask(&mut authority, input);
            if ran_out {
                assert_eq!(
                    got,
                    Answer {
                        moved: Some((Phase::Expired, WorkOrderStepKind::Decision, 2)),
                        refused: Some(Refusal::OfferExpired),
                        ..refused(Refusal::OfferExpired)
                    },
                    "the expiry is recorded and the input refused at {now}"
                );
                assert_eq!(authority.state().lifecycle_phase, Phase::Expired);
            } else {
                assert!(
                    got.moved.is_some() && got.refused.is_none(),
                    "admitted at {now}"
                );
            }
        }
        // A counterpart's accept and decline were decided on the other
        // side, which owns the expiry.
        let mut through_exchange = offered(Kind::Counterpart);
        assert_eq!(
            ask(
                &mut through_exchange,
                Input::Decline {
                    actor: Relation::Acceptor,
                    expected_version: 1,
                    now_utc_ms: now,
                }
            ),
            moved(Phase::Declined, WorkOrderStepKind::Decision, 2)
        );
        // An expiry reported by a commit is admitted only once due.
        let mut reported = offered(Kind::Member);
        let expected = if ran_out {
            moved(Phase::Expired, WorkOrderStepKind::Decision, 2)
        } else {
            invalid(Invalid::OfferStillStands)
        };
        assert_eq!(
            ask(&mut reported, Input::Expire { now_utc_ms: now }),
            expected
        );
    }
    // A replacement observes no expiry, and an offer that states no time
    // never runs out.
    let mut past = offered(Kind::Member);
    assert_eq!(
        ask(&mut past, supersede),
        moved(Phase::Superseded, WorkOrderStepKind::Decision, 2)
    );
    let mut untimed = order(Phase::Offered, Kind::Principal, Kind::Member, None);
    assert_eq!(
        ask(
            &mut untimed,
            Input::Expire {
                now_utc_ms: u64::MAX
            }
        ),
        invalid(Invalid::OfferStillStands)
    );
}

#[test]
fn an_accepted_order_ends_by_its_holders_closure_a_hand_over_a_lapse_or_a_sever() {
    let accepted = |acceptor: Kind| order(Phase::Accepted, Kind::Principal, acceptor, None);
    let lapsed_refused = |cause: WorkOrderLapseKind| Answer {
        moved: Some((Phase::Lapsed, WorkOrderStepKind::Closure, 3)),
        lapse: Some(cause),
        ..refused(Refusal::OrderStateMismatch)
    };
    let lapsed = |cause: WorkOrderLapseKind| Answer {
        lapse: Some(cause),
        ..moved(Phase::Lapsed, WorkOrderStepKind::Closure, 3)
    };
    let gone = [
        (
            Subject {
                item: Item::Ended,
                ..Subject::HELD
            },
            WorkOrderLapseKind::ItemEndedOutsideOrder,
        ),
        (
            Subject {
                item: Item::NotInProgress,
                ..Subject::HELD
            },
            WorkOrderLapseKind::HolderClaimEnded,
        ),
        (
            Subject {
                claim: Claim::NoClaim,
                ..Subject::HELD
            },
            WorkOrderLapseKind::HolderClaimEnded,
        ),
        (
            Subject {
                claim: Claim::Another,
                ..Subject::HELD
            },
            WorkOrderLapseKind::HolderClaimEnded,
        ),
        (
            Subject {
                lease: Some(NOW),
                ..Subject::HELD
            },
            WorkOrderLapseKind::HolderClaimEnded,
        ),
    ];
    let still_held = Subject {
        lease: Some(NOW + 1),
        ..Subject::HELD
    };

    // Close: the holder, at its version, while it holds, on its standing.
    assert_eq!(
        ask(
            &mut accepted(Kind::Principal),
            close(Relation::Offerer, 2, Subject::NOT_READ, Standing::NotAsked)
        ),
        refused(Refusal::NotIntendedAcceptor)
    );
    assert_eq!(
        ask(
            &mut accepted(Kind::Principal),
            close(Relation::Acceptor, 1, Subject::HELD, Standing::Pinned)
        ),
        refused(Refusal::StaleOrderVersion)
    );
    assert_eq!(
        ask(
            &mut order(Phase::Offered, Kind::Principal, Kind::Principal, None),
            close(Relation::Acceptor, 1, Subject::HELD, Standing::Pinned)
        ),
        refused(Refusal::OrderStateMismatch)
    );
    for holder in [Kind::Principal, Kind::Member] {
        assert_eq!(
            ask(
                &mut accepted(holder),
                close(Relation::Acceptor, 2, Subject::NOT_READ, Standing::Pinned)
            ),
            needs(Facts::SubjectHold)
        );
        for (subject, cause) in gone {
            let mut authority = accepted(holder);
            assert_eq!(
                ask(
                    &mut authority,
                    close(Relation::Acceptor, 2, subject, Standing::Pinned)
                ),
                lapsed_refused(cause),
                "a holder that holds no longer cannot close"
            );
            assert_eq!(authority.state().lifecycle_phase, Phase::Lapsed);
        }
    }
    assert_eq!(
        ask(
            &mut accepted(Kind::Principal),
            close(Relation::Acceptor, 2, still_held, Standing::NotAsked)
        ),
        moved(Phase::Closed, WorkOrderStepKind::Closure, 3)
    );
    assert_eq!(
        ask(
            &mut accepted(Kind::Member),
            close(Relation::Acceptor, 2, still_held, Standing::NotAsked)
        ),
        needs(Facts::AcceptorStanding)
    );
    assert_eq!(
        ask(
            &mut accepted(Kind::Member),
            close(Relation::Acceptor, 2, still_held, Standing::NoAnswer)
        ),
        refused(Refusal::AuthorityNotLive)
    );
    assert_eq!(
        ask(
            &mut accepted(Kind::Member),
            close(Relation::Acceptor, 2, still_held, Standing::Pinned)
        ),
        moved(Phase::Closed, WorkOrderStepKind::Closure, 3)
    );
    // A counterpart's mirrored closure reads no item of this graph.
    assert_eq!(
        ask(
            &mut accepted(Kind::Counterpart),
            close(Relation::Acceptor, 2, Subject::NOT_READ, Standing::NotAsked)
        ),
        needs(Facts::AcceptorStanding)
    );
    assert_eq!(
        ask(
            &mut accepted(Kind::Counterpart),
            close(Relation::Acceptor, 2, gone[0].0, Standing::Pinned)
        ),
        moved(Phase::Closed, WorkOrderStepKind::Closure, 3)
    );

    // Hand-over: only to a successor the holder offered.
    assert_eq!(
        ask(
            &mut accepted(Kind::Member),
            Input::HandOver {
                successor_offered_by_holder: false
            }
        ),
        invalid(Invalid::SuccessorNotOfferedByHolder)
    );
    assert_eq!(
        ask(
            &mut accepted(Kind::Member),
            Input::HandOver {
                successor_offered_by_holder: true
            }
        ),
        moved(Phase::Closed, WorkOrderStepKind::Closure, 3)
    );

    // Lapse: only on a subject the holder holds no longer.
    let lapse = |subject: Subject| Input::Lapse {
        now_utc_ms: NOW,
        subject_item: subject.item,
        subject_claim: subject.claim,
        claim_lease_expires_at_utc_ms: subject.lease,
    };
    assert_eq!(
        ask(&mut accepted(Kind::Member), lapse(Subject::NOT_READ)),
        needs(Facts::SubjectHold)
    );
    assert_eq!(
        ask(&mut accepted(Kind::Member), lapse(still_held)),
        invalid(Invalid::HolderStillHolds)
    );
    for (subject, cause) in gone {
        assert_eq!(
            ask(&mut accepted(Kind::Member), lapse(subject)),
            lapsed(cause)
        );
    }
    assert_eq!(
        ask(&mut accepted(Kind::Counterpart), lapse(gone[0].0)),
        refused(Refusal::CounterpartDecides)
    );

    // Sever: who may ask.
    let sever = Sever::by_offerer();
    let ask_sever = |holder: Kind, sever: Sever| ask(&mut accepted(holder), sever.input());
    assert_eq!(
        ask_sever(
            Kind::Member,
            Sever {
                actor: Relation::Unbound,
                operator_mark: true,
                ..sever
            }
        ),
        refused(Refusal::ActorRequired)
    );
    for (actor, kind, mark, expected) in [
        (
            Relation::Neither,
            Kind::Principal,
            false,
            Some(Refusal::OrderNotFound),
        ),
        (
            Relation::Neither,
            Kind::Member,
            true,
            Some(Refusal::OrderNotFound),
        ),
        (
            Relation::Neither,
            Kind::Counterpart,
            true,
            Some(Refusal::OrderNotFound),
        ),
        (
            Relation::Acceptor,
            Kind::Member,
            true,
            Some(Refusal::NotOfferer),
        ),
        (
            Relation::Acceptor,
            Kind::Principal,
            false,
            Some(Refusal::NotOfferer),
        ),
        // The mark adds nothing to a party: a marked acceptor stays on the
        // acceptor's side, and a marked offerer is admitted as the offerer.
        (
            Relation::Acceptor,
            Kind::Principal,
            true,
            Some(Refusal::NotOfferer),
        ),
        (Relation::Offerer, Kind::Principal, true, None),
        (Relation::Neither, Kind::Principal, true, None),
        (Relation::Offerer, Kind::Member, false, None),
    ] {
        let got = ask_sever(
            Kind::Member,
            Sever {
                actor,
                actor_kind: kind,
                operator_mark: mark,
                ..sever
            },
        );
        match expected {
            Some(reason) => assert_eq!(got, refused(reason), "{actor:?} {kind:?} mark {mark}"),
            None => assert_eq!(
                got,
                needs(Facts::HolderSeatEnd),
                "{actor:?} {kind:?} mark {mark} is admitted to ask"
            ),
        }
    }
    assert_eq!(
        ask_sever(
            Kind::Member,
            Sever {
                expected_version: 1,
                ..sever
            }
        ),
        refused(Refusal::StaleOrderVersion)
    );
    assert_eq!(
        ask(
            &mut order(Phase::Offered, Kind::Principal, Kind::Member, None),
            Sever {
                expected_version: 1,
                ..sever
            }
            .input()
        ),
        refused(Refusal::OrderStateMismatch)
    );
    assert_eq!(
        ask_sever(Kind::Counterpart, sever),
        refused(Refusal::CounterpartDecides)
    );

    // The subject decides first: a holder that holds no longer is a lapse,
    // with no answer of a host.
    assert_eq!(
        ask_sever(
            Kind::Member,
            Sever {
                subject: Subject::NOT_READ,
                ..sever
            }
        ),
        needs(Facts::SubjectHold)
    );
    for holder in [Kind::Principal, Kind::Member] {
        for (subject, cause) in gone {
            assert_eq!(
                ask_sever(
                    holder,
                    Sever {
                        subject,
                        host_answers_installed: false,
                        store_holds_steps: false,
                        holder_seat_end: WorkOrderSeatEndAnswer::Stands,
                        ..sever
                    }
                ),
                lapsed(cause)
            );
        }
    }

    // A holder that still has the claim is ended only where the host knows
    // its seat to have ended.
    assert_eq!(
        ask_sever(
            Kind::Principal,
            Sever {
                holder_seat_end: WorkOrderSeatEndAnswer::Ended,
                ..sever
            }
        ),
        refused(Refusal::OrderStateMismatch),
        "a holder with no seat is a live holder"
    );
    assert_eq!(
        ask_sever(
            Kind::Member,
            Sever {
                host_answers_installed: false,
                holder_seat_end: WorkOrderSeatEndAnswer::Ended,
                ..sever
            }
        ),
        refused(Refusal::AuthorityNotLive)
    );
    assert_eq!(
        ask_sever(
            Kind::Member,
            Sever {
                store_holds_steps: false,
                holder_seat_end: WorkOrderSeatEndAnswer::Ended,
                ..sever
            }
        ),
        refused(Refusal::AuthorityFenceUnsupported)
    );
    for (seat_end, expected) in [
        (
            WorkOrderSeatEndAnswer::NotAsked,
            needs(Facts::HolderSeatEnd),
        ),
        (
            WorkOrderSeatEndAnswer::Stands,
            refused(Refusal::OrderStateMismatch),
        ),
        (
            WorkOrderSeatEndAnswer::CannotTell,
            refused(Refusal::AuthorityNotLive),
        ),
        (
            WorkOrderSeatEndAnswer::Ended,
            moved(Phase::Severed, WorkOrderStepKind::Closure, 3),
        ),
    ] {
        let mut authority = accepted(Kind::Member);
        let before = authority.state().clone();
        assert_eq!(
            ask(
                &mut authority,
                Sever {
                    holder_seat_end: seat_end,
                    ..sever
                }
                .input()
            ),
            expected,
            "{seat_end:?}"
        );
        if seat_end != WorkOrderSeatEndAnswer::Ended {
            assert_eq!(
                authority.state(),
                &before,
                "nothing is ended on {seat_end:?}"
            );
        }
    }
    // The asker's own standing, where it stands on one.
    for asker in [Kind::Member, Kind::Counterpart] {
        let by = Sever {
            actor_kind: asker,
            holder_seat_end: WorkOrderSeatEndAnswer::Ended,
            ..sever
        };
        assert_eq!(ask_sever(Kind::Member, by), needs(Facts::AskerStanding));
        assert_eq!(
            ask_sever(
                Kind::Member,
                Sever {
                    asker_standing: Standing::Other,
                    ..by
                }
            ),
            refused(Refusal::AuthorityNotLive)
        );
        assert_eq!(
            ask_sever(
                Kind::Member,
                Sever {
                    asker_standing: Standing::Pinned,
                    ..by
                }
            ),
            moved(Phase::Severed, WorkOrderStepKind::Closure, 3)
        );
    }
}

#[test]
fn a_read_classifies_an_order_against_the_present_and_moves_nothing() {
    use WorkOrderStandingKind as Kinded;
    let cases = [
        (
            order(Phase::Offered, Kind::Principal, Kind::Member, Some(NOW)),
            classify(NOW - 1, Subject::NOT_READ),
            stands(Kinded::Current),
        ),
        (
            order(Phase::Offered, Kind::Principal, Kind::Member, Some(NOW)),
            classify(NOW, Subject::NOT_READ),
            stands(Kinded::OfferExpiredUnobserved),
        ),
        (
            order(
                Phase::Offered,
                Kind::Principal,
                Kind::Counterpart,
                Some(NOW),
            ),
            classify(NOW + 1, Subject::NOT_READ),
            stands(Kinded::OfferExpiredUnobserved),
        ),
        (
            order(Phase::Offered, Kind::Principal, Kind::Member, None),
            classify(u64::MAX, Subject::NOT_READ),
            stands(Kinded::Current),
        ),
        (
            order(Phase::Accepted, Kind::Principal, Kind::Member, Some(1)),
            classify(NOW, Subject::HELD),
            stands(Kinded::Current),
        ),
        (
            order(Phase::Accepted, Kind::Principal, Kind::Member, None),
            classify(NOW, Subject::NOT_READ),
            stands(Kinded::Current),
        ),
        (
            order(Phase::Accepted, Kind::Principal, Kind::Member, None),
            classify(
                NOW,
                Subject {
                    item: Item::Ended,
                    ..Subject::HELD
                },
            ),
            stands(Kinded::ItemEndedUnobserved),
        ),
        (
            order(Phase::Accepted, Kind::Principal, Kind::Principal, None),
            classify(
                NOW,
                Subject {
                    lease: Some(NOW),
                    ..Subject::HELD
                },
            ),
            stands(Kinded::HolderLapsedUnobserved),
        ),
        (
            order(Phase::Accepted, Kind::Principal, Kind::Member, None),
            classify(
                NOW,
                Subject {
                    claim: Claim::Another,
                    ..Subject::HELD
                },
            ),
            stands(Kinded::HolderLapsedUnobserved),
        ),
        (
            order(Phase::Accepted, Kind::Principal, Kind::Counterpart, None),
            classify(
                NOW,
                Subject {
                    item: Item::Ended,
                    ..Subject::HELD
                },
            ),
            stands(Kinded::Current),
        ),
        (
            order(Phase::Lapsed, Kind::Principal, Kind::Member, None),
            classify(
                NOW,
                Subject {
                    item: Item::Ended,
                    ..Subject::HELD
                },
            ),
            stands(Kinded::Current),
        ),
        (
            Authority::new(),
            classify(NOW, Subject::HELD),
            refused(Refusal::OrderNotFound),
        ),
    ];
    for (mut authority, input, expected) in cases {
        let before = authority.state().clone();
        assert_eq!(ask(&mut authority, input), expected, "{before:?}");
        assert_eq!(authority.state(), &before, "a read moves nothing");
    }
}

/// What each move does to the subject item of this graph and to the
/// attention bound to it, and that no other answer carries an act.
#[test]
fn a_move_names_what_it_does_to_the_subject_item_and_its_attention() {
    let offered = |offerer: Kind, acceptor: Kind| order(Phase::Offered, offerer, acceptor, None);
    let accepted = |acceptor: Kind| order(Phase::Accepted, Kind::Principal, acceptor, None);
    let acts = |authority: &mut Authority, input: Input| subject_acts(&apply(authority, input));
    let accept = |subject: WorkOrderOfferedSubject| Input::Accept {
        actor: Relation::Acceptor,
        expected_version: 1,
        now_utc_ms: NOW,
        host_answers_installed: true,
        store_holds_steps: true,
        acceptor_standing: Standing::Pinned,
        offerer_standing: Standing::Pinned,
        offered_subject: subject,
        subject_revision: REVISION,
        item_preconditions: WorkOrderItemPreconditions::Hold,
    };

    // An accepted assignment creates the proposed item and claims it at
    // the created item's first revision, whoever of this graph accepts and
    // whoever offered; it stops nothing.
    for (offerer, acceptor) in [
        (Kind::Principal, Kind::Principal),
        (Kind::Principal, Kind::Member),
        (Kind::Counterpart, Kind::Principal),
        (Kind::Counterpart, Kind::Member),
    ] {
        let mut authority = offered(offerer, acceptor);
        assert_eq!(
            acts(&mut authority, accept(WorkOrderOfferedSubject::Proposed)),
            vec![Act::Create, Act::Claim(1, NOW)],
            "an assignment from a {offerer:?} to a {acceptor:?}"
        );
        assert_eq!(authority.state().lifecycle_phase, Phase::Accepted);
    }
    // An accepted transfer releases the item at the revision the order
    // pinned, claims it at the next, and stops the item's attention.
    for acceptor in [Kind::Principal, Kind::Member] {
        let mut authority = offered(Kind::Principal, acceptor);
        assert_eq!(
            acts(&mut authority, accept(WorkOrderOfferedSubject::Existing)),
            vec![
                Act::Release(REVISION),
                Act::Claim(REVISION + 1, NOW),
                Act::Stop(NOW)
            ],
            "a transfer to a {acceptor:?}"
        );
        assert_eq!(authority.state().lifecycle_phase, Phase::Accepted);
    }
    // The other side of an exchange accepts an assignment: its item is in
    // its own graph.
    let mut mirrored_accept = offered(Kind::Principal, Kind::Counterpart);
    assert_eq!(
        acts(
            &mut mirrored_accept,
            accept(WorkOrderOfferedSubject::Proposed)
        ),
        Vec::new()
    );
    assert_eq!(mirrored_accept.state().lifecycle_phase, Phase::Accepted);
    // A transfer keeps its item in this graph: with a party on the other
    // side of an exchange it is refused, whatever the host would answer,
    // and nothing is moved.
    for (offerer, acceptor) in [
        (Kind::Principal, Kind::Counterpart),
        (Kind::Counterpart, Kind::Principal),
        (Kind::Counterpart, Kind::Member),
    ] {
        for (host, store, standing) in [
            (true, true, Standing::Pinned),
            (false, false, Standing::NotAsked),
            (true, true, Standing::Other),
        ] {
            let mut authority = offered(offerer, acceptor);
            let effects = apply(
                &mut authority,
                Input::Accept {
                    actor: Relation::Acceptor,
                    expected_version: 1,
                    now_utc_ms: NOW,
                    host_answers_installed: host,
                    store_holds_steps: store,
                    acceptor_standing: standing,
                    offerer_standing: standing,
                    offered_subject: WorkOrderOfferedSubject::Existing,
                    subject_revision: REVISION,
                    item_preconditions: WorkOrderItemPreconditions::Hold,
                },
            );
            assert_eq!(
                answer(&effects),
                refused(Refusal::CustodyStaysLocal),
                "a transfer from a {offerer:?} to a {acceptor:?}"
            );
            assert_eq!(subject_acts(&effects), Vec::new());
            assert_eq!(authority.state().lifecycle_phase, Phase::Offered);
        }
    }
    // An accept that does not move the order carries nothing.
    let mut refused_accept = offered(Kind::Principal, Kind::Member);
    assert_eq!(
        acts(
            &mut refused_accept,
            Input::Accept {
                actor: Relation::Offerer,
                expected_version: 1,
                now_utc_ms: NOW,
                host_answers_installed: true,
                store_holds_steps: true,
                acceptor_standing: Standing::Pinned,
                offerer_standing: Standing::Pinned,
                offered_subject: WorkOrderOfferedSubject::Existing,
                subject_revision: REVISION,
                item_preconditions: WorkOrderItemPreconditions::Hold,
            }
        ),
        Vec::new()
    );

    // A holder's closure closes the item with the outcome it states, at the
    // revision read with the subject. It names no stop: the item's own
    // close stops the attention bound to it.
    let close = |outcome: WorkOrderCloseKind, subject: Subject| Input::Close {
        actor: Relation::Acceptor,
        expected_version: 2,
        now_utc_ms: NOW,
        subject_item: subject.item,
        subject_claim: subject.claim,
        claim_lease_expires_at_utc_ms: subject.lease,
        host_answers_installed: true,
        store_holds_steps: true,
        holder_standing: Standing::Pinned,
        outcome,
        subject_revision: REVISION,
        item_preconditions: WorkOrderItemPreconditions::Hold,
    };
    for holder in [Kind::Principal, Kind::Member] {
        for outcome in WorkOrderCloseKind::ALL {
            let mut authority = accepted(holder);
            assert_eq!(
                acts(&mut authority, close(outcome, Subject::HELD)),
                vec![Act::Close(outcome, REVISION, NOW)],
                "a {holder:?} closes as {outcome:?}"
            );
            assert_eq!(authority.state().lifecycle_phase, Phase::Closed);
        }
    }
    // The mirrored closure of the other side touches nothing of this graph.
    let mut mirrored = accepted(Kind::Counterpart);
    assert_eq!(
        acts(
            &mut mirrored,
            close(WorkOrderCloseKind::Completed, Subject::NOT_READ)
        ),
        Vec::new()
    );
    assert_eq!(mirrored.state().lifecycle_phase, Phase::Closed);
    // A closure by a holder that holds no longer records the lapse, and a
    // lapse stops nothing and touches no item.
    let lost = Subject {
        item: Item::InProgress,
        claim: Claim::Another,
        lease: None,
    };
    let mut lapsing = accepted(Kind::Member);
    assert_eq!(
        acts(&mut lapsing, close(WorkOrderCloseKind::Completed, lost)),
        Vec::new()
    );
    assert_eq!(lapsing.state().lifecycle_phase, Phase::Lapsed);

    // A sever at a seat end releases the gone holder's claim at the
    // revision read and stops the item's attention; a sever that records a
    // lapse does neither.
    let mut severing = accepted(Kind::Member);
    assert_eq!(
        acts(
            &mut severing,
            Sever {
                holder_seat_end: WorkOrderSeatEndAnswer::Ended,
                ..Sever::by_offerer()
            }
            .input()
        ),
        vec![Act::Release(REVISION), Act::Stop(NOW)]
    );
    assert_eq!(severing.state().lifecycle_phase, Phase::Severed);
    let mut sever_lapsing = accepted(Kind::Member);
    assert_eq!(
        acts(
            &mut sever_lapsing,
            Sever {
                subject: lost,
                ..Sever::by_offerer()
            }
            .input()
        ),
        Vec::new()
    );
    assert_eq!(sever_lapsing.state().lifecycle_phase, Phase::Lapsed);

    // Every other move of an order carries no act.
    for (mut authority, input, to) in [
        (
            offered(Kind::Principal, Kind::Member),
            Input::Decline {
                actor: Relation::Acceptor,
                expected_version: 1,
                now_utc_ms: NOW,
            },
            Phase::Declined,
        ),
        (
            offered(Kind::Principal, Kind::Member),
            Input::Withdraw {
                actor: Relation::Offerer,
                expected_version: 1,
                now_utc_ms: NOW,
            },
            Phase::Withdrawn,
        ),
        (
            offered(Kind::Principal, Kind::Member),
            Input::Supersede {
                actor: Relation::Offerer,
            },
            Phase::Superseded,
        ),
        (
            order(Phase::Offered, Kind::Principal, Kind::Member, Some(NOW)),
            Input::Expire { now_utc_ms: NOW },
            Phase::Expired,
        ),
        (
            accepted(Kind::Member),
            Input::HandOver {
                successor_offered_by_holder: true,
            },
            Phase::Closed,
        ),
        (
            accepted(Kind::Member),
            Input::Lapse {
                now_utc_ms: NOW,
                subject_item: lost.item,
                subject_claim: lost.claim,
                claim_lease_expires_at_utc_ms: lost.lease,
            },
            Phase::Lapsed,
        ),
    ] {
        assert_eq!(acts(&mut authority, input.clone()), Vec::new(), "{input:?}");
        assert_eq!(authority.state().lifecycle_phase, to, "{input:?}");
    }
}

/// The typed way back for a SENDING half whose holder is gone. The other
/// side, as the acceptor of the half, reports that its holder's seat ended;
/// this graph cannot check a seat in another graph and believes the report
/// as it believes that party's decline or closure. The half ends severed
/// for the cause `PartySeatEnded`, with no act on any item of this graph.
/// It stands on the version, a host that answers, a store that holds and
/// the acceptor's own standing, asked in that order, and no fact of a
/// subject or of a seat end changes it. A half that is not accepted is
/// refused, and a party of this graph cannot make it: an acceptor of this
/// graph is answered `not_offerer`, and the offerer's or an operator's
/// sever of such an order stays `counterpart_decides`.
#[test]
fn the_other_side_severs_its_sending_half_for_its_holders_ended_seat() {
    let report = Sever {
        actor: Relation::Acceptor,
        actor_kind: Kind::Counterpart,
        subject: Subject::NOT_READ,
        ..Sever::by_offerer()
    };
    let standing = |asker_standing: Standing| Sever {
        asker_standing,
        ..report
    };
    for offerer in [Kind::Principal, Kind::Member] {
        let sending = || order(Phase::Accepted, offerer, Kind::Counterpart, None);
        // The version, the host, the hold, the standing: in that order.
        assert_eq!(
            ask(
                &mut sending(),
                Sever {
                    expected_version: 3,
                    host_answers_installed: false,
                    store_holds_steps: false,
                    ..report
                }
                .input()
            ),
            refused(Refusal::StaleOrderVersion)
        );
        assert_eq!(
            ask(
                &mut sending(),
                Sever {
                    host_answers_installed: false,
                    store_holds_steps: false,
                    ..standing(Standing::Pinned)
                }
                .input()
            ),
            refused(Refusal::AuthorityNotLive)
        );
        assert_eq!(
            ask(
                &mut sending(),
                Sever {
                    store_holds_steps: false,
                    ..standing(Standing::Pinned)
                }
                .input()
            ),
            refused(Refusal::AuthorityFenceUnsupported)
        );
        assert_eq!(
            ask(&mut sending(), report.input()),
            needs(Facts::AskerStanding)
        );
        for changed in [Standing::NoAnswer, Standing::Other] {
            assert_eq!(
                ask(&mut sending(), standing(changed).input()),
                refused(Refusal::AuthorityNotLive),
                "{changed:?}"
            );
        }

        // On the pinned standing the half ends severed, for its holder's
        // ended seat (the cause the helper `moved` states), whatever the
        // subject facts and the seat-end answer are: none is read.
        for item in Item::ALL {
            for claim in Claim::ALL {
                for holder_seat_end in WorkOrderSeatEndAnswer::ALL {
                    let mut half = sending();
                    let effects = apply(
                        &mut half,
                        Sever {
                            subject: Subject {
                                item,
                                claim,
                                lease: None,
                            },
                            holder_seat_end,
                            ..standing(Standing::Pinned)
                        }
                        .input(),
                    );
                    assert_eq!(
                        answer(&effects),
                        moved(Phase::Severed, WorkOrderStepKind::Closure, 3),
                        "{item:?}, {claim:?}, {holder_seat_end:?}"
                    );
                    assert_eq!(subject_acts(&effects), Vec::new());
                    assert_eq!(half.state().lifecycle_phase, Phase::Severed);
                    assert_eq!(half.state().version, 3);
                }
            }
        }

        // Asked again, the severed half is an ended order (the repeat of
        // the same report is the service's to answer from its key).
        let mut half = sending();
        ask(&mut half, standing(Standing::Pinned).input());
        let before = half.state().clone();
        assert_eq!(
            ask(
                &mut half,
                Sever {
                    expected_version: 3,
                    ..standing(Standing::Pinned)
                }
                .input()
            ),
            refused(Refusal::OrderStateMismatch)
        );
        assert_eq!(
            ask(&mut half, standing(Standing::Pinned).input()),
            refused(Refusal::StaleOrderVersion)
        );
        assert_eq!(half.state(), &before);

        // A half that is not accepted: an offered one is declined by the
        // other side, not severed; an ended one is no order to sever.
        for (phase, version) in [
            (Phase::Offered, 1),
            (Phase::Declined, 2),
            (Phase::Closed, 3),
        ] {
            let mut other = order(phase, offerer, Kind::Counterpart, None);
            assert_eq!(
                ask(
                    &mut other,
                    Sever {
                        expected_version: version,
                        ..standing(Standing::Pinned)
                    }
                    .input()
                ),
                refused(Refusal::OrderStateMismatch),
                "{phase:?}"
            );
            assert_eq!(other.state().lifecycle_phase, phase);
        }

        // A party of this graph cannot make it.
        assert_eq!(
            ask(
                &mut sending(),
                Sever {
                    actor: Relation::Offerer,
                    actor_kind: offerer,
                    ..standing(Standing::Pinned)
                }
                .input()
            ),
            refused(Refusal::CounterpartDecides)
        );
        assert_eq!(
            ask(
                &mut sending(),
                Sever {
                    actor: Relation::Neither,
                    actor_kind: Kind::Principal,
                    operator_mark: true,
                    ..standing(Standing::Pinned)
                }
                .input()
            ),
            refused(Refusal::CounterpartDecides)
        );
    }
    // An acceptor of this graph cannot sever its own order, whatever the
    // host answers about it.
    for acceptor in [Kind::Principal, Kind::Member] {
        for offerer in Kind::ALL {
            let mut local = order(Phase::Accepted, offerer, acceptor, None);
            assert_eq!(
                ask(
                    &mut local,
                    Sever {
                        actor_kind: acceptor,
                        ..standing(Standing::Pinned)
                    }
                    .input()
                ),
                refused(Refusal::NotOfferer),
                "a {acceptor:?} acceptor of a {offerer:?}"
            );
            assert_eq!(local.state().lifecycle_phase, Phase::Accepted);
        }
    }
}

/// The other side of an exchange, as the offerer of a RECEIVING half, ends
/// the half for its holder's ended seat, where the host of this graph knows
/// that seat to have ended. The order alone ends: the move names the cause
/// `PartySeatEnded` and no act on the item, so the holder's claim and the
/// item's attention stay under this graph's own rules. Asked in the holder's
/// own graph, by an operator of the host or by a local offerer, the same
/// sever still releases the claim and stops the attention. Everything
/// before the move is answered as it was: a seat that stands, a seat the
/// host cannot tell of, a standing that changed.
#[test]
fn the_other_side_severs_a_receiving_half_for_its_holders_ended_seat_and_names_no_act() {
    let across = Sever {
        actor_kind: Kind::Counterpart,
        holder_seat_end: WorkOrderSeatEndAnswer::Ended,
        asker_standing: Standing::Pinned,
        ..Sever::by_offerer()
    };
    let receiving = || order(Phase::Accepted, Kind::Counterpart, Kind::Member, None);

    // The order alone ends.
    let mut half = receiving();
    let effects = apply(&mut half, across.input());
    assert_eq!(
        answer(&effects),
        moved(Phase::Severed, WorkOrderStepKind::Closure, 3)
    );
    assert_eq!(subject_acts(&effects), Vec::new());
    assert_eq!(half.state().lifecycle_phase, Phase::Severed);
    assert_eq!(half.state().version, 3);

    // An operator of the host, on the same half: the claim is released and
    // the attention stopped, as before.
    let mut by_operator = receiving();
    let effects = apply(
        &mut by_operator,
        Sever {
            actor: Relation::Neither,
            actor_kind: Kind::Principal,
            operator_mark: true,
            holder_seat_end: WorkOrderSeatEndAnswer::Ended,
            ..Sever::by_offerer()
        }
        .input(),
    );
    assert_eq!(
        subject_acts(&effects),
        vec![Act::Release(REVISION), Act::Stop(NOW)]
    );
    assert_eq!(by_operator.state().lifecycle_phase, Phase::Severed);

    // A local offerer of a local order: released and stopped, as before.
    for offerer in [Kind::Principal, Kind::Member] {
        let mut local = order(Phase::Accepted, offerer, Kind::Member, None);
        let effects = apply(
            &mut local,
            Sever {
                actor_kind: offerer,
                holder_seat_end: WorkOrderSeatEndAnswer::Ended,
                asker_standing: Standing::Pinned,
                ..Sever::by_offerer()
            }
            .input(),
        );
        assert_eq!(
            subject_acts(&effects),
            vec![Act::Release(REVISION), Act::Stop(NOW)],
            "{offerer:?}"
        );
    }

    // Asked across, everything before the move is answered as it was.
    assert_eq!(
        ask(
            &mut receiving(),
            Sever {
                holder_seat_end: WorkOrderSeatEndAnswer::Stands,
                ..across
            }
            .input()
        ),
        refused(Refusal::OrderStateMismatch)
    );
    assert_eq!(
        ask(
            &mut receiving(),
            Sever {
                holder_seat_end: WorkOrderSeatEndAnswer::CannotTell,
                ..across
            }
            .input()
        ),
        refused(Refusal::AuthorityNotLive)
    );
    for changed in [Standing::NoAnswer, Standing::Other] {
        let mut unchanged = receiving();
        assert_eq!(
            ask(
                &mut unchanged,
                Sever {
                    asker_standing: changed,
                    ..across
                }
                .input()
            ),
            refused(Refusal::AuthorityNotLive),
            "{changed:?}"
        );
        assert_eq!(unchanged.state().lifecycle_phase, Phase::Accepted);
    }
}

/// The host's own sever of one half of an order, for its withdrawal of the
/// exchange that carries the order (a sending half whose exchange is gone
/// would otherwise stand offered or accepted for ever). It is asked with
/// the host's origin bound and no party bound, for that cause: anything
/// else is no input. An order that is no half of that exchange answers as
/// one that does not exist. An offered half and an accepted half move to
/// severed and name the cause; a half that has ended, one that is severed
/// already included, is refused and moves nothing (the repeat of the same
/// sever is the service's to answer, from the key its first commit
/// recorded). The input ends the order with its reason and names no act
/// on a subject item, on either half: the receiving item, its claim and
/// its attention are untouched (a live local claim goes on under the
/// normal local rules). It reads no clock: an offered half past its
/// stated time is severed like any offered half.
#[test]
fn the_hosts_sever_ends_a_half_of_a_withdrawn_exchange() {
    let by_the_host = |of_the_exchange: bool| Input::SeverByHost {
        host_origin_bound: true,
        actor: Relation::Unbound,
        of_the_exchange,
        cause: WorkOrderSeverCauseKind::ExchangeWithdrawn,
    };
    let no_order = refused(Refusal::OrderNotFound);
    let ended = refused(Refusal::OrderStateMismatch);
    let halves = [
        // A sending half: its acceptor is on the other side.
        (Kind::Principal, Kind::Counterpart),
        (Kind::Member, Kind::Counterpart),
        // A receiving half: its offerer is on the other side.
        (Kind::Counterpart, Kind::Principal),
        (Kind::Counterpart, Kind::Member),
    ];
    for (offerer, acceptor) in halves {
        for (phase, step, version) in [
            (Phase::Offered, WorkOrderStepKind::Decision, 2),
            (Phase::Accepted, WorkOrderStepKind::Closure, 3),
        ] {
            // No half of the withdrawn exchange: as no order, nothing
            // moves.
            let mut other = order(phase, offerer, acceptor, None);
            assert_eq!(ask(&mut other, by_the_host(false)), no_order);
            assert_eq!(other.state().lifecycle_phase, phase);

            // With or without a stated time, run out or not: the input
            // reads no clock.
            let mut past_its_time = order(phase, offerer, acceptor, Some(1));
            assert_eq!(
                ask(&mut past_its_time, by_the_host(true)),
                severed_by_the_host(step, version)
            );
            let mut half = order(phase, offerer, acceptor, None);
            let effects = apply(&mut half, by_the_host(true));
            assert_eq!(
                answer(&effects),
                severed_by_the_host(step, version),
                "a {phase:?} half of {offerer:?} to {acceptor:?}"
            );
            assert_eq!(subject_acts(&effects), Vec::new());
            assert_eq!(half.state().lifecycle_phase, Phase::Severed);
            assert_eq!(half.state().version, version);
            // Asked again, the severed half is an ended order: refused,
            // and nothing moves.
            let before = half.state().clone();
            assert_eq!(ask(&mut half, by_the_host(true)), ended);
            assert_eq!(half.state(), &before);
            // The severed order is no order of another exchange either.
            assert_eq!(ask(&mut half, by_the_host(false)), no_order);
        }
        // A half that ended otherwise is no order to sever.
        for (phase, version) in [
            (Phase::Declined, 2),
            (Phase::Withdrawn, 2),
            (Phase::Superseded, 2),
            (Phase::Expired, 2),
            (Phase::Closed, 3),
            (Phase::Lapsed, 3),
        ] {
            let state = State {
                lifecycle_phase: phase,
                version,
                offer_expires_at_utc_ms: Some(1),
                offerer_kind: offerer,
                acceptor_kind: acceptor,
                take_back_requested: false,
            };
            // Not every ended phase is one a half can be in.
            let Ok(mut ended_half) = Authority::recover_from_state(state.clone()) else {
                continue;
            };
            assert_eq!(ask(&mut ended_half, by_the_host(true)), ended, "{state:?}");
            assert_eq!(ended_half.state(), &state);
        }
    }
    // A half severed at its holder's seat end is an ended order too, and
    // the record keeps the cause it holds.
    let mut seat_ended = order(Phase::Severed, Kind::Counterpart, Kind::Member, None);
    assert_eq!(ask(&mut seat_ended, by_the_host(true)), ended);

    // An order of this graph alone is no half of any exchange, whatever
    // the shell says of it; and no order is none.
    for phase in [Phase::Offered, Phase::Accepted] {
        for of_the_exchange in [false, true] {
            let mut local = order(phase, Kind::Principal, Kind::Member, None);
            assert_eq!(ask(&mut local, by_the_host(of_the_exchange)), no_order);
            assert_eq!(local.state().lifecycle_phase, phase);
        }
    }
    for of_the_exchange in [false, true] {
        assert_eq!(
            ask(&mut Authority::new(), by_the_host(of_the_exchange)),
            no_order
        );
    }

    // Who asks, and for what, comes first: without the host's origin, with
    // a party bound, or for another cause it is no input, in every phase
    // and whatever the order is.
    let no_input = invalid(Invalid::NotTheHostsWithdrawal);
    let mut probes = 0_u64;
    for state in every_state() {
        for host_origin_bound in [false, true] {
            for actor in Relation::ALL {
                for of_the_exchange in [false, true] {
                    for cause in WorkOrderSeverCauseKind::ALL {
                        let admitted = host_origin_bound
                            && actor == Relation::Unbound
                            && cause == WorkOrderSeverCauseKind::ExchangeWithdrawn;
                        if admitted {
                            continue;
                        }
                        let mut authority = Authority::recover_from_state(state.clone()).unwrap();
                        assert_eq!(
                            ask(
                                &mut authority,
                                Input::SeverByHost {
                                    host_origin_bound,
                                    actor,
                                    of_the_exchange,
                                    cause,
                                }
                            ),
                            no_input,
                            "origin {host_origin_bound}, {actor:?}, {cause:?} on {state:?}"
                        );
                        assert_eq!(authority.state(), &state);
                        probes += 1;
                    }
                }
            }
        }
    }
    // Of the 48 inputs of a state, the two the host asks for the
    // withdrawal (of the exchange or not) are admitted.
    assert_eq!(probes, every_state().len() as u64 * 46);
}

/// An order held by this graph has a party of this graph. An offer by the
/// other side of an exchange to the other side of an exchange is no input
/// of the lifecycle (as an offer to oneself is not), decided on the
/// request's own two parties: after the bound actor and the stated time,
/// before the offerer's standing is asked, so no host is asked anything.
/// And no stored order with the other side on both ends is a state of the
/// machine.
#[test]
fn an_order_has_a_party_of_this_graph() {
    let between_exchanges = Offer {
        offerer_kind: Kind::Counterpart,
        acceptor_kind: Kind::Counterpart,
        ..Offer::plain()
    };
    // Whatever every later fact is, asked or not.
    let mut asked = 0_u64;
    for acceptor_is_offerer in [false, true] {
        for host_answers_installed in [true, false] {
            for store_holds_steps in [true, false] {
                for offerer_standing in Standing::ALL {
                    for acceptor_answer in WorkOrderAcceptorAnswer::ALL {
                        for item_preconditions in Checks::ALL {
                            let offer = Offer {
                                acceptor_is_offerer,
                                host_answers_installed,
                                store_holds_steps,
                                offerer_standing,
                                acceptor_answer,
                                item_preconditions,
                                ..between_exchanges
                            };
                            assert_eq!(
                                offer.ask(),
                                invalid(Invalid::NoPartyOfThisGraph),
                                "itself {acceptor_is_offerer}, host {host_answers_installed}, store holds {store_holds_steps}, {offerer_standing:?}, {acceptor_answer:?}, {item_preconditions:?}"
                            );
                            asked += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        asked,
        2 * 2
            * 2
            * Standing::ALL.len() as u64
            * WorkOrderAcceptorAnswer::ALL.len() as u64
            * Checks::ALL.len() as u64
    );

    // The bound actor and the stated time answer before it.
    assert_eq!(
        Offer {
            offerer_bound: false,
            ..between_exchanges
        }
        .ask(),
        refused(Refusal::ActorRequired)
    );
    assert_eq!(
        Offer {
            offer_expires_at_utc_ms: Some(NOW),
            ..between_exchanges
        }
        .ask(),
        invalid(Invalid::OfferTimeAlreadyOut)
    );

    // One party of this graph on either side: decided as before.
    for acceptor_kind in [Kind::Principal, Kind::Member] {
        assert_eq!(
            Offer {
                acceptor_kind,
                ..between_exchanges
            }
            .ask(),
            needs(Facts::OffererStanding),
            "the other side offers to a {acceptor_kind:?}"
        );
    }
    assert_eq!(
        Offer {
            offerer_kind: Kind::Principal,
            ..between_exchanges
        }
        .ask(),
        needs(Facts::AcceptorAnswers)
    );
    assert_eq!(
        Offer {
            offerer_kind: Kind::Member,
            ..between_exchanges
        }
        .ask(),
        needs(Facts::OffererStanding)
    );
    assert_eq!(
        Offer {
            offerer_kind: Kind::Principal,
            acceptor_answer: WorkOrderAcceptorAnswer::Present,
            ..between_exchanges
        }
        .ask(),
        moved(Phase::Offered, WorkOrderStepKind::Offer, 1)
    );

    // No order with the other side on both ends is a state of the machine.
    for state in every_state() {
        assert!(
            state.lifecycle_phase == Phase::Absent
                || state.offerer_kind != Kind::Counterpart
                || state.acceptor_kind != Kind::Counterpart,
            "{state:?}"
        );
    }
    for (phase, version) in [
        (Phase::Offered, 1),
        (Phase::Accepted, 2),
        (Phase::Declined, 2),
        (Phase::Closed, 3),
    ] {
        let state = State {
            lifecycle_phase: phase,
            version,
            offer_expires_at_utc_ms: None,
            offerer_kind: Kind::Counterpart,
            acceptor_kind: Kind::Counterpart,
            take_back_requested: false,
        };
        assert!(
            Authority::recover_from_state(state.clone()).is_err(),
            "{state:?}"
        );
    }
}

/// The order service's own checks of the subject item (the item's own
/// preconditions) are no decision of the machine, but the machine owns
/// WHERE they run. At an offer: the offerer's own standing with the host
/// first, then the item's preconditions, then everything about the
/// acceptor. At an accept and a closure: the item's preconditions first,
/// then the caller's own standing, then the other party's. So an input
/// that is wrong twice is answered by the item's own refusal against every
/// answer about the OTHER party, and against the caller's own standing at
/// an accept and a closure only: a member whose seat was replaced,
/// offering an item that also fails, is answered `authority_not_live`.
/// The machine never sees a failed precondition: the shell answers the
/// refusal itself and asks no further.
#[test]
fn the_items_own_preconditions_are_asked_where_they_run() {
    let asks = needs(Facts::ItemPreconditions);
    let unchecked = Offer {
        item_preconditions: Checks::NotAsked,
        ..Offer::plain()
    };

    // An OFFER. Whatever the acceptor's kind, and with or without a host
    // and a holding store, the offerer's own checks are asked for first:
    // nothing of the acceptor answers before them.
    for acceptor_kind in Kind::ALL {
        for host_answers_installed in [true, false] {
            for store_holds_steps in [true, false] {
                let offer = Offer {
                    host_answers_installed,
                    store_holds_steps,
                    acceptor_kind,
                    ..unchecked
                };
                assert_eq!(
                    offer.ask(),
                    asks,
                    "to a {acceptor_kind:?}, host {host_answers_installed}, store holds {store_holds_steps}"
                );
            }
        }
    }
    // Everything about the offerer answers before them.
    assert_eq!(
        Offer {
            offerer_bound: false,
            ..unchecked
        }
        .ask(),
        refused(Refusal::ActorRequired)
    );
    assert_eq!(
        Offer {
            offer_expires_at_utc_ms: Some(NOW),
            ..unchecked
        }
        .ask(),
        invalid(Invalid::OfferTimeAlreadyOut)
    );
    let by_a_member = Offer {
        offerer_kind: Kind::Member,
        ..unchecked
    };
    assert_eq!(
        Offer {
            host_answers_installed: false,
            ..by_a_member
        }
        .ask(),
        refused(Refusal::AuthorityNotLive)
    );
    assert_eq!(
        Offer {
            store_holds_steps: false,
            ..by_a_member
        }
        .ask(),
        refused(Refusal::AuthorityFenceUnsupported)
    );
    assert_eq!(by_a_member.ask(), needs(Facts::OffererStanding));
    assert_eq!(
        Offer {
            offerer_standing: Standing::Other,
            ..by_a_member
        }
        .ask(),
        refused(Refusal::AuthorityNotLive)
    );
    assert_eq!(
        Offer {
            offerer_standing: Standing::Pinned,
            ..by_a_member
        }
        .ask(),
        asks
    );
    assert_eq!(
        Offer {
            acceptor_is_offerer: true,
            ..unchecked
        }
        .ask(),
        invalid(Invalid::OffererIsAcceptor)
    );
    // Behind them, the acceptor's stage answers as it did.
    assert_eq!(
        Offer {
            acceptor_kind: Kind::Member,
            host_answers_installed: false,
            ..Offer::plain()
        }
        .ask(),
        refused(Refusal::AuthorityNotLive)
    );
    assert_eq!(
        Offer {
            acceptor_kind: Kind::Counterpart,
            store_holds_steps: false,
            ..Offer::plain()
        }
        .ask(),
        refused(Refusal::AuthorityFenceUnsupported)
    );
    assert_eq!(
        Offer {
            acceptor_kind: Kind::Member,
            ..Offer::plain()
        }
        .ask(),
        needs(Facts::AcceptorAnswers)
    );
    assert_eq!(
        Offer::plain().ask(),
        moved(Phase::Offered, WorkOrderStepKind::Offer, 1)
    );

    // An ACCEPT. After the party, the version, the state, the offer's time
    // and the item's custody; before the acceptor's own standing and the
    // offerer's.
    let accept_as = |expected_version: u64,
                     host: bool,
                     store: bool,
                     subject: WorkOrderOfferedSubject,
                     checks: Checks| Input::Accept {
        actor: Relation::Acceptor,
        expected_version,
        now_utc_ms: NOW,
        host_answers_installed: host,
        store_holds_steps: store,
        acceptor_standing: Standing::NotAsked,
        offerer_standing: Standing::NotAsked,
        offered_subject: subject,
        subject_revision: REVISION,
        item_preconditions: checks,
    };
    let proposed = WorkOrderOfferedSubject::Proposed;
    for (offerer, acceptor) in [
        (Kind::Principal, Kind::Principal),
        (Kind::Principal, Kind::Member),
        (Kind::Member, Kind::Member),
        (Kind::Counterpart, Kind::Principal),
        (Kind::Counterpart, Kind::Member),
        (Kind::Principal, Kind::Counterpart),
    ] {
        for host in [true, false] {
            for store in [true, false] {
                let mut offered = order(Phase::Offered, offerer, acceptor, None);
                assert_eq!(
                    ask(
                        &mut offered,
                        accept_as(1, host, store, proposed, Checks::NotAsked)
                    ),
                    asks,
                    "by a {acceptor:?} of a {offerer:?}'s offer, host {host}, store holds {store}"
                );
            }
        }
    }
    let mut stale = order(Phase::Offered, Kind::Principal, Kind::Member, None);
    assert_eq!(
        ask(
            &mut stale,
            accept_as(2, false, false, proposed, Checks::NotAsked)
        ),
        refused(Refusal::StaleOrderVersion)
    );
    let mut ran_out = order(Phase::Offered, Kind::Principal, Kind::Member, Some(NOW));
    assert_eq!(
        ask(
            &mut ran_out,
            accept_as(1, false, false, proposed, Checks::NotAsked)
        ),
        Answer {
            refused: Some(Refusal::OfferExpired),
            ..moved(Phase::Expired, WorkOrderStepKind::Decision, 2)
        }
    );
    let mut across = order(Phase::Offered, Kind::Counterpart, Kind::Principal, None);
    assert_eq!(
        ask(
            &mut across,
            accept_as(
                1,
                false,
                false,
                WorkOrderOfferedSubject::Existing,
                Checks::NotAsked
            )
        ),
        refused(Refusal::CustodyStaysLocal)
    );
    // Behind them, the host's stage answers as it did.
    let to_a_member = || order(Phase::Offered, Kind::Principal, Kind::Member, None);
    assert_eq!(
        ask(
            &mut to_a_member(),
            accept_as(1, false, true, proposed, Checks::Hold)
        ),
        refused(Refusal::AuthorityNotLive)
    );
    assert_eq!(
        ask(
            &mut to_a_member(),
            accept_as(1, true, false, proposed, Checks::Hold)
        ),
        refused(Refusal::AuthorityFenceUnsupported)
    );
    assert_eq!(
        ask(
            &mut to_a_member(),
            accept_as(1, true, true, proposed, Checks::Hold)
        ),
        needs(Facts::AcceptorStanding)
    );
    let mut to_a_principal = order(Phase::Offered, Kind::Principal, Kind::Principal, None);
    assert_eq!(
        ask(
            &mut to_a_principal,
            accept_as(1, false, false, proposed, Checks::Hold)
        ),
        moved(Phase::Accepted, WorkOrderStepKind::Decision, 2)
    );

    // A CLOSURE by a holder of this graph. After the subject was read and
    // the holder found holding it (a lapse answers before them); before
    // the holder's own standing.
    let close_as = |subject: Subject, host: bool, store: bool, checks: Checks| Input::Close {
        actor: Relation::Acceptor,
        expected_version: 2,
        now_utc_ms: NOW,
        subject_item: subject.item,
        subject_claim: subject.claim,
        claim_lease_expires_at_utc_ms: subject.lease,
        host_answers_installed: host,
        store_holds_steps: store,
        holder_standing: Standing::NotAsked,
        outcome: WorkOrderCloseKind::Completed,
        subject_revision: REVISION,
        item_preconditions: checks,
    };
    let held_by = |holder: Kind| order(Phase::Accepted, Kind::Principal, holder, None);
    for holder in [Kind::Principal, Kind::Member] {
        for host in [true, false] {
            for store in [true, false] {
                assert_eq!(
                    ask(
                        &mut held_by(holder),
                        close_as(Subject::HELD, host, store, Checks::NotAsked)
                    ),
                    asks,
                    "by a {holder:?}, host {host}, store holds {store}"
                );
            }
        }
    }
    assert_eq!(
        ask(
            &mut held_by(Kind::Member),
            close_as(Subject::NOT_READ, false, false, Checks::NotAsked)
        ),
        needs(Facts::SubjectHold)
    );
    let lost = Subject {
        claim: Claim::Another,
        ..Subject::HELD
    };
    assert_eq!(
        ask(
            &mut held_by(Kind::Member),
            close_as(lost, false, false, Checks::NotAsked)
        ),
        Answer {
            lapse: Some(WorkOrderLapseKind::HolderClaimEnded),
            refused: Some(Refusal::OrderStateMismatch),
            ..moved(Phase::Lapsed, WorkOrderStepKind::Closure, 3)
        }
    );
    // Behind them, the host's stage answers as it did.
    assert_eq!(
        ask(
            &mut held_by(Kind::Member),
            close_as(Subject::HELD, false, true, Checks::Hold)
        ),
        refused(Refusal::AuthorityNotLive)
    );
    assert_eq!(
        ask(
            &mut held_by(Kind::Member),
            close_as(Subject::HELD, true, false, Checks::Hold)
        ),
        refused(Refusal::AuthorityFenceUnsupported)
    );
    assert_eq!(
        ask(
            &mut held_by(Kind::Member),
            close_as(Subject::HELD, true, true, Checks::Hold)
        ),
        needs(Facts::AcceptorStanding)
    );
    assert_eq!(
        ask(
            &mut held_by(Kind::Principal),
            close_as(Subject::HELD, false, false, Checks::Hold)
        ),
        moved(Phase::Closed, WorkOrderStepKind::Closure, 3)
    );
    // A closure mirrored from the other side of an exchange checks no item
    // of this graph and is not asked: it stands on the host alone.
    for checks in Checks::ALL {
        assert_eq!(
            ask(
                &mut held_by(Kind::Counterpart),
                close_as(Subject::NOT_READ, true, true, checks)
            ),
            needs(Facts::AcceptorStanding)
        );
        assert_eq!(
            ask(
                &mut held_by(Kind::Counterpart),
                close_as(Subject::NOT_READ, false, true, checks)
            ),
            refused(Refusal::AuthorityNotLive)
        );
    }

    // No order is offered, accepted or closed by a holder of this graph
    // while the item's own preconditions were not asked for.
    for state in every_state() {
        for input in every_input(state.version) {
            let unasked = match &input {
                Input::Offer {
                    item_preconditions, ..
                }
                | Input::Accept {
                    item_preconditions, ..
                } => *item_preconditions == Checks::NotAsked,
                Input::Close {
                    item_preconditions, ..
                } => {
                    *item_preconditions == Checks::NotAsked
                        && state.acceptor_kind != Kind::Counterpart
                }
                _ => false,
            };
            if !unasked {
                continue;
            }
            let mut authority =
                Authority::recover_from_state(state.clone()).expect("an admitted state");
            let moved_to = ask(&mut authority, input.clone())
                .moved
                .map(|(to, _, _)| to);
            assert!(
                !matches!(
                    moved_to,
                    Some(Phase::Offered | Phase::Accepted | Phase::Closed)
                ),
                "{input:?} on {state:?} moved to {moved_to:?} before the item's own preconditions"
            );
        }
    }
}

/// Every state the invariants admit: each phase at its version, each pair
/// of party kinds, an offer that states no time, a time before the probes'
/// clock, and one after it, and each of them with and without a request to
/// take the offer back (a request is one version of its own).
fn every_state() -> Vec<State> {
    let mut states = Vec::new();
    for phase in Phase::ALL {
        for offerer in Kind::ALL {
            for acceptor in Kind::ALL {
                for expires in [None, Some(1), Some(3)] {
                    let versions: &[u64] = match phase {
                        Phase::Absent => &[0],
                        Phase::Offered => &[1],
                        Phase::Accepted
                        | Phase::Declined
                        | Phase::Withdrawn
                        | Phase::Superseded
                        | Phase::Expired => &[2],
                        Phase::Closed | Phase::Lapsed => &[3],
                        // Severed from accepted, or by the host from
                        // offered.
                        Phase::Severed => &[2, 3],
                    };
                    for version in versions {
                        for requested in [false, true] {
                            let state = State {
                                lifecycle_phase: phase,
                                version: *version + u64::from(requested),
                                offer_expires_at_utc_ms: expires,
                                offerer_kind: offerer,
                                acceptor_kind: acceptor,
                                take_back_requested: requested,
                            };
                            if Authority::recover_from_state(state.clone()).is_ok() {
                                states.push(state);
                            }
                        }
                    }
                }
            }
        }
    }
    states
}

/// Every input, over the whole domain of each typed fact; a clock of 2
/// against stated times and leases of 2 and 3 (at and after it) and none;
/// and the two versions `version` and `version + 1`.
fn every_input(version: u64) -> Vec<Input> {
    const CLOCK: u64 = 2;
    let bools = [false, true];
    let instants = [None, Some(2), Some(3)];
    let versions = [version, version + 1];
    let mut inputs = Vec::new();
    for offerer_bound in bools {
        for offerer_kind in Kind::ALL {
            for acceptor_is_offerer in bools {
                for offer_expires_at_utc_ms in instants {
                    for host_answers_installed in bools {
                        for store_holds_steps in bools {
                            for offerer_standing in Standing::ALL {
                                for acceptor_kind in Kind::ALL {
                                    for acceptor_answer in WorkOrderAcceptorAnswer::ALL {
                                        for acceptor_apply in WorkOrderApplyAnswer::ALL {
                                            for item_preconditions in Checks::ALL {
                                                inputs.push(Input::Offer {
                                                    offerer_bound,
                                                    offerer_kind,
                                                    acceptor_is_offerer,
                                                    now_utc_ms: CLOCK,
                                                    offer_expires_at_utc_ms,
                                                    host_answers_installed,
                                                    store_holds_steps,
                                                    offerer_standing,
                                                    acceptor_kind,
                                                    acceptor_answer,
                                                    acceptor_apply,
                                                    item_preconditions,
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
        }
    }
    for actor in Relation::ALL {
        inputs.push(Input::Supersede { actor });
        for expected_version in versions {
            inputs.push(Input::Decline {
                actor,
                expected_version,
                now_utc_ms: CLOCK,
            });
            inputs.push(Input::Withdraw {
                actor,
                expected_version,
                now_utc_ms: CLOCK,
            });
            for host_answers_installed in bools {
                for store_holds_steps in bools {
                    for acceptor_standing in Standing::ALL {
                        for offerer_standing in Standing::ALL {
                            for offered_subject in WorkOrderOfferedSubject::ALL {
                                for item_preconditions in Checks::ALL {
                                    inputs.push(Input::Accept {
                                        actor,
                                        expected_version,
                                        now_utc_ms: CLOCK,
                                        host_answers_installed,
                                        store_holds_steps,
                                        acceptor_standing,
                                        offerer_standing,
                                        offered_subject,
                                        subject_revision: REVISION,
                                        item_preconditions,
                                    });
                                }
                            }
                        }
                    }
                    for subject_item in Item::ALL {
                        for subject_claim in Claim::ALL {
                            for claim_lease_expires_at_utc_ms in instants {
                                for holder_standing in Standing::ALL {
                                    for outcome in WorkOrderCloseKind::ALL {
                                        for item_preconditions in Checks::ALL {
                                            inputs.push(Input::Close {
                                                actor,
                                                expected_version,
                                                now_utc_ms: CLOCK,
                                                subject_item,
                                                subject_claim,
                                                claim_lease_expires_at_utc_ms,
                                                host_answers_installed,
                                                store_holds_steps,
                                                holder_standing,
                                                outcome,
                                                subject_revision: REVISION,
                                                item_preconditions,
                                            });
                                        }
                                    }
                                }
                                for actor_kind in Kind::ALL {
                                    for operator_mark in bools {
                                        for holder_seat_end in WorkOrderSeatEndAnswer::ALL {
                                            for asker_standing in Standing::ALL {
                                                inputs.push(Input::Sever {
                                                    actor,
                                                    actor_kind,
                                                    operator_mark,
                                                    expected_version,
                                                    now_utc_ms: CLOCK,
                                                    subject_item,
                                                    subject_claim,
                                                    claim_lease_expires_at_utc_ms,
                                                    host_answers_installed,
                                                    store_holds_steps,
                                                    holder_seat_end,
                                                    asker_standing,
                                                    subject_revision: REVISION,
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
        }
    }
    for successor_offered_by_holder in bools {
        inputs.push(Input::HandOver {
            successor_offered_by_holder,
        });
    }
    inputs.push(Input::Expire { now_utc_ms: CLOCK });
    for host_origin_bound in bools {
        for actor in Relation::ALL {
            for of_the_exchange in bools {
                for cause in WorkOrderSeverCauseKind::ALL {
                    inputs.push(Input::SeverByHost {
                        host_origin_bound,
                        actor,
                        of_the_exchange,
                        cause,
                    });
                }
            }
        }
    }
    for subject_item in Item::ALL {
        for subject_claim in Claim::ALL {
            for claim_lease_expires_at_utc_ms in instants {
                inputs.push(Input::Lapse {
                    now_utc_ms: CLOCK,
                    subject_item,
                    subject_claim,
                    claim_lease_expires_at_utc_ms,
                });
                inputs.push(Input::ClassifyStanding {
                    now_utc_ms: CLOCK,
                    subject_item,
                    subject_claim,
                    claim_lease_expires_at_utc_ms,
                });
            }
        }
    }
    inputs
}

#[test]
fn every_input_in_every_phase_is_total_and_only_moves_where_intended() {
    let states = every_state();
    // 10 phases, 9 pairs of kinds, 3 stated times, less what the invariants
    // refuse: an absent order with a stated time, an expired one without,
    // a counterpart's offer withdrawn, replaced or expired, a counterpart
    // holder lapsed, a holder severed that is no member unless the order is
    // a half of a pair (which the host severs, from offered at the second
    // version or from accepted at the third), and an order with the other
    // side of an exchange on both ends. And 42 more that hold a request to
    // take the offer back: a half whose acceptor is on the other side
    // (2 kinds of offerer, 3 stated times), offered, accepted, declined,
    // withdrawn, closed, or severed from offered or from accepted, each
    // one version further on.
    assert_eq!(states.len(), 243, "the states the invariants admit");
    let per_state = every_input(0).len() as u64;
    let mut applied = 0_u64;
    let mut moves = 0_u64;
    let mut subject_moves = 0_u64;
    for state in &states {
        for input in every_input(state.version) {
            let mut authority =
                Authority::recover_from_state(state.clone()).expect("an admitted state");
            let transition = WorkOrderLifecycleMachineMutator::apply(&mut authority, input.clone())
                .unwrap_or_else(|error| panic!("{input:?} on {state:?} has no arm: {error:?}"));
            applied += 1;
            let got = answer(transition.effects());
            let after = authority.state();
            let is_read = matches!(input, Input::ClassifyStanding { .. });

            // What the move does to the subject item of this graph and to
            // its attention: an accepted assignment creates and claims, an
            // accepted transfer releases, claims and stops, a holder's
            // closure closes with the outcome it states, a sever releases
            // and stops. Nothing else carries an act, and nothing does
            // where the holder is the other side of an exchange.
            let here = state.acceptor_kind != Kind::Counterpart;
            let expected_acts = match (&input, got.moved.map(|(to, _, _)| to)) {
                (
                    Input::Accept {
                        offered_subject,
                        now_utc_ms,
                        ..
                    },
                    Some(Phase::Accepted),
                ) if here => match offered_subject {
                    // A created item starts at revision 1.
                    WorkOrderOfferedSubject::Proposed => {
                        vec![Act::Create, Act::Claim(1, *now_utc_ms)]
                    }
                    // Released at the pinned revision, claimed at the next.
                    WorkOrderOfferedSubject::Existing => vec![
                        Act::Release(REVISION),
                        Act::Claim(REVISION + 1, *now_utc_ms),
                        Act::Stop(*now_utc_ms),
                    ],
                },
                (
                    Input::Close {
                        outcome,
                        now_utc_ms,
                        ..
                    },
                    Some(Phase::Closed),
                ) if here => vec![Act::Close(*outcome, REVISION, *now_utc_ms)],
                // A sever at a holder's seat end asked in this graph (its
                // local offerer, an operator) releases and stops. The one
                // the other side reports for its sending half names no act,
                // and neither does the one the other side asks for as the
                // offerer of a receiving half: an exchange ends the order
                // and never releases an item of the mob that holds it.
                (
                    Input::Sever {
                        actor, now_utc_ms, ..
                    },
                    Some(Phase::Severed),
                ) if here
                    && !(*actor == Relation::Offerer
                        && state.offerer_kind == Kind::Counterpart) =>
                {
                    vec![Act::Release(REVISION), Act::Stop(*now_utc_ms)]
                }
                _ => Vec::new(),
            };
            assert_eq!(
                subject_acts(transition.effects()),
                expected_acts,
                "{input:?} on {state:?}"
            );
            if !expected_acts.is_empty() {
                subject_moves += 1;
            }

            // One answer of a known shape.
            let shapes = [
                got.moved.is_some() && got.refused.is_none(),
                got.moved.is_some() && got.refused.is_some(),
                got.moved.is_none() && got.refused.is_some(),
                got.invalid.is_some(),
                got.facts.is_some(),
                got.standing.is_some(),
            ];
            let exclusive = usize::from(got.moved.is_some() || got.refused.is_some())
                + usize::from(got.invalid.is_some())
                + usize::from(got.facts.is_some())
                + usize::from(got.standing.is_some());
            // A sever names its cause, and only a sever does: the host's
            // its withdrawn exchange, a party's the holder's ended seat.
            let by_the_host = matches!(input, Input::SeverByHost { .. });
            assert_eq!(
                got.severed,
                match got.moved {
                    Some((Phase::Severed, _, _)) if by_the_host =>
                        Some(WorkOrderSeverCauseKind::ExchangeWithdrawn),
                    Some((Phase::Severed, _, _)) => Some(WorkOrderSeverCauseKind::PartySeatEnded),
                    _ => None,
                },
                "{input:?} on {state:?}"
            );
            assert!(
                shapes.iter().any(|shape| *shape) && exclusive == 1,
                "{input:?} on {state:?} answers {got:?}"
            );
            assert_eq!(
                got.standing.is_some() || (is_read && got.refused.is_some()),
                is_read,
                "only a read is classified: {input:?} on {state:?}"
            );

            match got.moved {
                None => {
                    assert_eq!(after, state, "{input:?} moves nothing");
                    assert_eq!(got.lapse, None, "a lapse is a move");
                }
                Some((to, step, version)) => {
                    moves += 1;
                    assert!(
                        !matches!(
                            state.lifecycle_phase,
                            Phase::Declined
                                | Phase::Withdrawn
                                | Phase::Superseded
                                | Phase::Expired
                                | Phase::Closed
                                | Phase::Lapsed
                                | Phase::Severed
                        ),
                        "an ended order never moves: {input:?} on {state:?}"
                    );
                    assert_eq!(after.lifecycle_phase, to);
                    // One move leaves the phase as it is: the offerer's
                    // request to take an offer back from the other side,
                    // made once.
                    let take_back = to == state.lifecycle_phase;
                    assert_eq!(
                        take_back,
                        matches!(&input, Input::Withdraw { actor, .. } if *actor == Relation::Offerer)
                            && state.lifecycle_phase == Phase::Offered
                            && state.acceptor_kind == Kind::Counterpart
                            && !state.take_back_requested,
                        "{input:?} on {state:?}"
                    );
                    assert_eq!(
                        after.take_back_requested,
                        state.take_back_requested || take_back,
                        "a request is set once, by the request, and never cleared"
                    );
                    assert_eq!(after.version, state.version + 1);
                    assert_eq!(version, after.version);
                    let expected_step = match (state.lifecycle_phase, to) {
                        (Phase::Absent, Phase::Offered) => WorkOrderStepKind::Offer,
                        (
                            Phase::Offered,
                            Phase::Accepted
                            | Phase::Declined
                            | Phase::Withdrawn
                            | Phase::Superseded
                            | Phase::Expired,
                        ) => WorkOrderStepKind::Decision,
                        (Phase::Accepted, Phase::Closed | Phase::Lapsed | Phase::Severed) => {
                            WorkOrderStepKind::Closure
                        }
                        // Only the host's sever ends an offered order so.
                        (Phase::Offered, Phase::Severed) if by_the_host => {
                            WorkOrderStepKind::Decision
                        }
                        (Phase::Offered, Phase::Offered) if take_back => {
                            WorkOrderStepKind::TakeBack
                        }
                        other => panic!("{input:?} moved {other:?}"),
                    };
                    assert_eq!(step, expected_step);
                    assert_eq!(
                        got.lapse.is_some(),
                        to == Phase::Lapsed,
                        "a lapse names its cause, and only a lapse does"
                    );
                    if state.lifecycle_phase != Phase::Absent {
                        assert_eq!(after.offerer_kind, state.offerer_kind);
                        assert_eq!(after.acceptor_kind, state.acceptor_kind);
                        assert_eq!(after.offer_expires_at_utc_ms, state.offer_expires_at_utc_ms);
                    }
                    // A move that is also refused: an offer met past its
                    // time, and a closure by a holder that holds no longer.
                    match got.refused {
                        None => {}
                        Some(Refusal::OfferExpired) => assert_eq!(to, Phase::Expired),
                        Some(Refusal::OrderStateMismatch) => {
                            assert_eq!(to, Phase::Lapsed);
                            assert!(matches!(input, Input::Close { .. }));
                        }
                        Some(other) => panic!("{input:?} moved and refused {other:?}"),
                    }
                }
            }
            Authority::recover_from_state(after.clone())
                .unwrap_or_else(|error| panic!("{input:?} on {state:?} left {after:?}: {error:?}"));
        }
    }
    assert_eq!(applied, per_state * 243, "every input met every state");
    assert!(moves > 0);
    assert!(subject_moves > 0 && subject_moves < moves);
}

/// Taking an offer back from the other side of an exchange. The offerer of
/// a still-offered sending half cannot withdraw it; its withdraw is a
/// request: one step that ends nothing, takes a version of its own and
/// names no act on an item. A second request is the other side's to decide.
/// The other side honours the request by its own withdraw, at the version
/// it read, and the half ends withdrawn; where it accepts or declines
/// first, that is admitted as ever and the request stays on the record.
/// Without a request an acceptor withdraws nothing, an order decided in
/// this graph is withdrawn by its offerer as ever, and no such order, and
/// no absent one, is a state that holds a request. Neither arm reads the
/// clock: the offers here are past their stated time.
#[test]
fn an_offerer_asks_to_take_an_offer_back_and_only_the_other_side_ends_it() {
    let withdraw = |actor: Relation, expected_version: u64| Input::Withdraw {
        actor,
        expected_version,
        now_utc_ms: NOW,
    };
    let at = |state: &State| {
        Authority::recover_from_state(state.clone()).expect("a state the invariants admit")
    };
    for offerer in [Kind::Principal, Kind::Member] {
        // The request: a step of its own that ends nothing.
        let mut half = order(Phase::Offered, offerer, Kind::Counterpart, Some(1));
        let effects = apply(&mut half, withdraw(Relation::Offerer, 1));
        assert_eq!(
            answer(&effects),
            moved(Phase::Offered, WorkOrderStepKind::TakeBack, 2)
        );
        assert_eq!(subject_acts(&effects), Vec::new());
        let requested = State {
            lifecycle_phase: Phase::Offered,
            version: 2,
            offer_expires_at_utc_ms: Some(1),
            offerer_kind: offerer,
            acceptor_kind: Kind::Counterpart,
            take_back_requested: true,
        };
        assert_eq!(half.state(), &requested);

        // A second request is the other side's to decide; a stale one is
        // stale; nobody else is anybody.
        assert_eq!(
            ask(&mut half, withdraw(Relation::Offerer, 2)),
            refused(Refusal::CounterpartDecides)
        );
        assert_eq!(
            ask(&mut half, withdraw(Relation::Offerer, 1)),
            refused(Refusal::StaleOrderVersion)
        );
        assert_eq!(
            ask(&mut half, withdraw(Relation::Neither, 2)),
            refused(Refusal::OrderNotFound)
        );
        assert_eq!(half.state(), &requested);

        // The other side honours it at the version it read, and only
        // there. A withdrawn half takes nothing more.
        assert_eq!(
            ask(&mut half, withdraw(Relation::Acceptor, 1)),
            refused(Refusal::StaleOrderVersion)
        );
        let mut honoured = at(&requested);
        let effects = apply(&mut honoured, withdraw(Relation::Acceptor, 2));
        assert_eq!(
            answer(&effects),
            moved(Phase::Withdrawn, WorkOrderStepKind::Decision, 3)
        );
        assert_eq!(subject_acts(&effects), Vec::new());
        assert!(honoured.state().take_back_requested);
        assert_eq!(
            ask(&mut honoured, withdraw(Relation::Acceptor, 3)),
            refused(Refusal::OrderStateMismatch)
        );
        assert_eq!(
            ask(&mut honoured, withdraw(Relation::Acceptor, 2)),
            refused(Refusal::StaleOrderVersion)
        );

        // Declined first: admitted as ever, one version on, and the
        // request stays on the record.
        let mut declined = at(&requested);
        assert_eq!(
            ask(
                &mut declined,
                Input::Decline {
                    actor: Relation::Acceptor,
                    expected_version: 2,
                    now_utc_ms: NOW,
                }
            ),
            moved(Phase::Declined, WorkOrderStepKind::Decision, 3)
        );
        assert!(declined.state().take_back_requested);
        assert_eq!(
            ask(&mut declined, withdraw(Relation::Acceptor, 3)),
            refused(Refusal::OrderStateMismatch)
        );

        // Accepted first: admitted at the version read, as ever.
        let mut accepted = at(&requested);
        assert_eq!(
            ask(
                &mut accepted,
                accept(Relation::Acceptor, 2, Standing::Pinned, Standing::Pinned)
            ),
            moved(Phase::Accepted, WorkOrderStepKind::Decision, 3)
        );
        assert!(accepted.state().take_back_requested);
        assert_eq!(
            ask(&mut accepted, withdraw(Relation::Acceptor, 3)),
            refused(Refusal::OrderStateMismatch)
        );

        // The host severs a half that holds a request as any offered half,
        // one version on.
        let mut severed = at(&requested);
        assert_eq!(
            ask(
                &mut severed,
                Input::SeverByHost {
                    host_origin_bound: true,
                    actor: Relation::Unbound,
                    of_the_exchange: true,
                    cause: WorkOrderSeverCauseKind::ExchangeWithdrawn,
                }
            ),
            severed_by_the_host(WorkOrderStepKind::Decision, 3)
        );
        assert!(severed.state().take_back_requested);

        // The other side's report of an ended seat finds no holder on a
        // half it took back: a stale version, then a state mismatch.
        for (expected_version, answered) in [
            (2, Refusal::StaleOrderVersion),
            (3, Refusal::OrderStateMismatch),
        ] {
            assert_eq!(
                ask(
                    &mut honoured,
                    Sever {
                        actor: Relation::Acceptor,
                        actor_kind: Kind::Counterpart,
                        subject: Subject::NOT_READ,
                        expected_version,
                        ..Sever::by_offerer()
                    }
                    .input()
                ),
                refused(answered)
            );
        }

        // Without a request the acceptor on the other side withdraws
        // nothing.
        let mut plain = order(Phase::Offered, offerer, Kind::Counterpart, None);
        assert_eq!(
            ask(&mut plain, withdraw(Relation::Acceptor, 1)),
            refused(Refusal::NotOfferer)
        );
        assert!(!plain.state().take_back_requested);
    }

    // An order decided in this graph is withdrawn by its offerer as ever.
    for acceptor in [Kind::Principal, Kind::Member] {
        let mut local = order(Phase::Offered, Kind::Principal, acceptor, None);
        assert_eq!(
            ask(&mut local, withdraw(Relation::Offerer, 1)),
            moved(Phase::Withdrawn, WorkOrderStepKind::Decision, 2)
        );
        assert!(!local.state().take_back_requested);
    }

    // No order decided here, and no absent one, holds a request; and a
    // request is a version of its own.
    for (phase, version, acceptor) in [
        (Phase::Offered, 2, Kind::Member),
        (Phase::Offered, 2, Kind::Principal),
        (Phase::Absent, 0, Kind::Counterpart),
        (Phase::Offered, 1, Kind::Counterpart),
        (Phase::Withdrawn, 2, Kind::Counterpart),
    ] {
        let state = State {
            lifecycle_phase: phase,
            version,
            offer_expires_at_utc_ms: None,
            offerer_kind: Kind::Principal,
            acceptor_kind: acceptor,
            take_back_requested: true,
        };
        assert!(
            Authority::recover_from_state(state.clone()).is_err(),
            "{state:?}"
        );
    }
    // A half of the other side is withdrawn only with a request.
    let unasked = State {
        lifecycle_phase: Phase::Withdrawn,
        version: 2,
        offer_expires_at_utc_ms: None,
        offerer_kind: Kind::Principal,
        acceptor_kind: Kind::Counterpart,
        take_back_requested: false,
    };
    assert!(Authority::recover_from_state(unasked).is_err());
}
