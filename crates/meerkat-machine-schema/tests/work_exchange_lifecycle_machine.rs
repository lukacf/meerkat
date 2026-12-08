//! Focused behavioural tests for the canonical `WorkExchangeLifecycleMachine`.
//!
//! The machine is realm-scoped: every test drives the ONE state of a host
//! realm's applied exchange declaration. It reads no record, no seat, no
//! load and no graph: the shell hands in what it read as raw facts (the
//! rows of the record, the rows of a declaration, the seats an apply read
//! and the number of each mob's latest load, what a graph holds of a
//! withdrawn row, how a write ended), and the machine decides. Rows,
//! members and seats are references here as they are for the machine:
//! texts it compares and never reads.
//!
//! [`every_phase_answers_every_input`] gives every input to a machine in
//! each of the nine phases.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};

use meerkat_machine_schema::catalog::dsl::work_exchange_lifecycle::{
    WorkExchangeApplyOutcome, WorkExchangeDeclarationVerdict, WorkExchangeGraphReading,
    WorkExchangeLaunchRefusal, WorkExchangeLaunchStanding, WorkExchangeLifecycleEffect,
    WorkExchangeLifecycleInput, WorkExchangeLifecycleInvalid,
    WorkExchangeLifecycleMachineAuthority, WorkExchangeLifecycleMachineMutator,
    WorkExchangeLifecyclePhase, WorkExchangeLifecycleRefusal, WorkExchangeOfferers,
    WorkExchangeRecordReading, WorkExchangeRoute, WorkExchangeRowStanding, WorkExchangeUsage,
    WorkExchangeWriteEnd,
};

type Authority = WorkExchangeLifecycleMachineAuthority;
type Input = WorkExchangeLifecycleInput;
type Effect = WorkExchangeLifecycleEffect;
type Phase = WorkExchangeLifecyclePhase;
type Refusal = WorkExchangeLifecycleRefusal;
type Invalid = WorkExchangeLifecycleInvalid;
type Reading = WorkExchangeRecordReading;
type Standing = WorkExchangeLaunchStanding;
type Verdict = WorkExchangeDeclarationVerdict;
type Graph = WorkExchangeGraphReading;
type Usage = WorkExchangeUsage;

// ---------------------------------------------------------------------
// The machine, one input at a time
// ---------------------------------------------------------------------

fn give(machine: &mut Authority, input: Input) -> Vec<Effect> {
    WorkExchangeLifecycleMachineMutator::apply(machine, input)
        .expect("every input resolves to an explicit typed transition")
        .effects()
        .to_vec()
}

/// `input` is taken and answers nothing.
fn taken(machine: &mut Authority, input: Input) {
    let answered = give(machine, input.clone());
    assert!(
        answered.is_empty(),
        "{input:?} answers nothing, got {answered:?}"
    );
}

/// `input` is refused with `reason` and changes nothing.
fn refused(machine: &mut Authority, input: Input, reason: Refusal) {
    let before = machine.state().clone();
    let answered = give(machine, input.clone());
    assert_eq!(
        answered,
        vec![Effect::InputRefused { reason }],
        "{input:?} is refused"
    );
    assert_eq!(machine.state(), &before, "a refusal changes nothing");
}

/// `input` is no input of the lifecycle, for `reason`, and changes nothing.
fn invalid(machine: &mut Authority, input: Input, reason: Invalid) {
    let before = machine.state().clone();
    let answered = give(machine, input.clone());
    assert_eq!(
        answered,
        vec![Effect::InputInvalid { reason }],
        "{input:?} is no input of the lifecycle"
    );
    assert_eq!(machine.state(), &before, "a fault changes nothing");
}

/// `question` is answered `answer` and changes nothing.
fn asked(machine: &mut Authority, question: Input, answer: Effect) {
    let before = machine.state().clone();
    let answered = give(machine, question.clone());
    assert_eq!(answered, vec![answer], "{question:?}");
    assert_eq!(machine.state(), &before, "a question changes nothing");
}

fn phase(machine: &Authority) -> Phase {
    machine.state().lifecycle_phase
}

// ---------------------------------------------------------------------
// Rows, members and seats
// ---------------------------------------------------------------------

/// A row's authority between two mobs of this host.
#[derive(Debug, Clone, Copy)]
struct Row {
    pair: &'static str,
    offering_mob: &'static str,
    /// The members that may offer; none: every member of the offering mob.
    offerers: &'static [&'static str],
    accepting_mob: &'static str,
    acceptor: &'static str,
}

/// `sales` lets its member `ana` offer to `kim` of `ops`.
const TO_OPS: Row = Row {
    pair: "to-ops",
    offering_mob: "sales",
    offerers: &["ana"],
    accepting_mob: "ops",
    acceptor: "kim",
};

/// `sales` lets every member offer to `lee` of `legal`.
const TO_LEGAL: Row = Row {
    pair: "to-legal",
    offering_mob: "sales",
    offerers: &[],
    accepting_mob: "legal",
    acceptor: "lee",
};

/// The row's reference: one text for a pair id at a generation.
fn row_ref(pair: &str, generation: u64) -> String {
    format!("{pair}@{generation}")
}

/// May the host ask to end an open half of the row of `pair` at
/// `generation`?
fn sever(pair: &str, generation: u64) -> Input {
    Input::ClassifySever {
        row: row_ref(pair, generation),
        pair: pair.to_string(),
        generation,
    }
}

/// One settled entry of a record: the highest settled generation of `pair`.
fn settled(pair: &str, generation: u64) -> Input {
    Input::AdoptSettled {
        row: row_ref(pair, generation),
        pair: pair.to_string(),
        generation,
    }
}

/// A member's reference: one text for a name in a mob.
fn member(mob: &str, name: &str) -> String {
    format!("{mob}/{name}")
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

fn offerers_of(row: Row) -> (WorkExchangeOfferers, BTreeSet<String>) {
    if row.offerers.is_empty() {
        (WorkExchangeOfferers::EveryMember, BTreeSet::new())
    } else {
        (WorkExchangeOfferers::Members, set(row.offerers))
    }
}

/// One row of the record: in force, or withdrawn at `withdrawn_at`.
fn adopt(row: Row, generation: u64, withdrawn_at: Option<u64>) -> Input {
    let (offerers, offerer_members) = offerers_of(row);
    Input::AdoptRow {
        row: row_ref(row.pair, generation),
        pair: row.pair.to_string(),
        generation,
        standing: if withdrawn_at.is_some() {
            WorkExchangeRowStanding::Withdrawn
        } else {
            WorkExchangeRowStanding::InForce
        },
        withdrawn_at: withdrawn_at.unwrap_or(0),
        offering_mob: row.offering_mob.to_string(),
        accepting_mob: row.accepting_mob.to_string(),
        offerers,
        offerer_members,
        acceptor: row.acceptor.to_string(),
        route: WorkExchangeRoute::SameHost,
        route_name: String::new(),
    }
}

/// One declared row, as the shell hands it in over the table `machine`
/// holds: the pair's row in force as read, and the reference of the pair at
/// the declaration's revision.
fn declare(machine: &Authority, row: Row, same_content: bool) -> Input {
    let state = machine.state();
    let new_row = row_ref(row.pair, state.staged_revision);
    let (offerers, offerer_members) = offerers_of(row);
    Input::DeclareRow {
        pair: row.pair.to_string(),
        row: state
            .in_force_row
            .get(row.pair)
            .cloned()
            .unwrap_or_else(|| new_row.clone()),
        new_row,
        offering_mob: row.offering_mob.to_string(),
        accepting_mob: row.accepting_mob.to_string(),
        offerers,
        offerer_members,
        acceptor: row.acceptor.to_string(),
        acceptor_member: member(row.accepting_mob, row.acceptor),
        same_content,
    }
}

fn begin_apply(revision: u64) -> Input {
    Input::BeginDeclaration {
        revision,
        for_launch: false,
        another_gateways_row: false,
    }
}

fn begin_launch(revision: u64) -> Input {
    Input::BeginDeclaration {
        revision,
        for_launch: true,
        another_gateways_row: false,
    }
}

/// The seats an apply read: `(mob, name, seat)` of each member, and the
/// number of each mob's latest load at the read and now.
#[derive(Debug, Clone, Default)]
struct Seats {
    accepting: BTreeMap<String, String>,
    offering: BTreeMap<String, String>,
    member_mob: BTreeMap<String, String>,
    member_name: BTreeMap<String, String>,
    read_at: BTreeMap<String, u64>,
    now: BTreeMap<String, u64>,
}

impl Seats {
    fn accepting(mut self, mob: &str, name: &str, seat: &str) -> Self {
        let reference = self.note(mob, name);
        self.accepting.insert(reference, seat.to_string());
        self
    }

    fn offering(mut self, mob: &str, name: &str, seat: &str) -> Self {
        let reference = self.note(mob, name);
        self.offering.insert(reference, seat.to_string());
        self
    }

    /// The number of `mob`'s latest load when the seats were read and now.
    fn loads(mut self, mob: &str, read_at: u64, now: u64) -> Self {
        self.read_at.insert(mob.to_string(), read_at);
        self.now.insert(mob.to_string(), now);
        self
    }

    fn note(&mut self, mob: &str, name: &str) -> String {
        let reference = member(mob, name);
        self.member_mob.insert(reference.clone(), mob.to_string());
        self.member_name.insert(reference.clone(), name.to_string());
        reference
    }

    fn pin(self) -> Input {
        Input::PinUnchanged {
            accepting: self.accepting,
            offering: self.offering,
            member_mob: self.member_mob,
            member_name: self.member_name,
            read_at: self.read_at,
            now: self.now,
        }
    }

    fn written(self) -> Input {
        Input::ApplyWritten {
            accepting: self.accepting,
            offering: self.offering,
            member_mob: self.member_mob,
            member_name: self.member_name,
            read_at: self.read_at,
            now: self.now,
        }
    }
}

/// The marks an answer or the state holds, as `(member reference, seat)`.
fn marks(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(reference, seat)| ((*reference).to_string(), (*seat).to_string()))
        .collect()
}

// ---------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------

/// A run that speaks, whose records keep the document, with this limit.
fn speaking(withdrawn_limit: u64) -> Authority {
    let mut machine = Authority::new();
    taken(
        &mut machine,
        Input::Open {
            speaks: true,
            keeps_document: true,
            withdrawn_limit,
        },
    );
    machine
}

/// A run that speaks for no composition.
fn candidate() -> Authority {
    let mut machine = Authority::new();
    taken(
        &mut machine,
        Input::Open {
            speaks: false,
            keeps_document: true,
            withdrawn_limit: 2,
        },
    );
    machine
}

/// Hand in a record of `rows` at `revision` and end the read as readable.
fn read(machine: &mut Authority, revision: u64, rows: &[Input]) -> Vec<Effect> {
    taken(machine, Input::BeginRecordRead);
    for row in rows {
        taken(machine, row.clone());
    }
    give(
        machine,
        Input::EndRecordRead {
            revision,
            readable: true,
        },
    )
}

/// A speaking run that read a record of `rows` at `revision`.
fn read_run(withdrawn_limit: u64, revision: u64, rows: &[Input]) -> Authority {
    let mut machine = speaking(withdrawn_limit);
    assert_eq!(
        read(&mut machine, revision, rows),
        vec![Effect::RecordAdopted { revision }]
    );
    machine
}

/// Hand in an apply's declaration of `rows` at `revision` and judge it.
fn judged(machine: &mut Authority, revision: u64, rows: &[(Row, bool)]) -> Verdict {
    taken(machine, begin_apply(revision));
    for (row, same_content) in rows {
        let input = declare(machine, *row, *same_content);
        taken(machine, input);
    }
    match give(machine, Input::JudgeDeclaration).as_slice() {
        [Effect::DeclarationJudged { verdict }] => *verdict,
        other => panic!("a declaration is judged, got {other:?}"),
    }
}

/// The run declares the table it read by an apply of the applied
/// declaration, which pins `seats`.
fn pinned(machine: &mut Authority, rows: &[Row], seats: Seats) -> Vec<Effect> {
    let revision = machine.state().revision;
    let declared: Vec<(Row, bool)> = rows.iter().map(|row| (*row, true)).collect();
    assert_eq!(judged(machine, revision, &declared), Verdict::Unchanged);
    give(machine, seats.pin())
}

/// The seats of the four members the two rows name, read and pinned in one
/// load of each mob.
fn four_seats() -> Seats {
    Seats::default()
        .accepting("ops", "kim", "seat-kim")
        .accepting("legal", "lee", "seat-lee")
        .offering("sales", "ana", "seat-ana")
        .offering("sales", "ben", "seat-ben")
        .loads("ops", 1, 1)
        .loads("legal", 1, 1)
        .loads("sales", 3, 3)
}

/// A run at revision 1 with both rows in force that declared its table
/// and pinned the four seats.
fn declared_run() -> Authority {
    let mut machine = read_run(2, 1, &[adopt(TO_OPS, 1, None), adopt(TO_LEGAL, 1, None)]);
    let answered = pinned(&mut machine, &[TO_OPS, TO_LEGAL], four_seats());
    assert_eq!(
        answered,
        vec![Effect::ApplyAnswered {
            outcome: WorkExchangeApplyOutcome::Unchanged,
            accepting: marks(&[("legal/lee", "seat-lee"), ("ops/kim", "seat-kim")]),
            offering: marks(&[("sales/ana", "seat-ana"), ("sales/ben", "seat-ben")]),
        }]
    );
    machine
}

/// `to-legal` with another acceptor: another authority for the pair.
const TO_LEGAL_MAX: Row = Row {
    acceptor: "max",
    ..TO_LEGAL
};

/// The declared run with an apply at revision 2 inside its record's write:
/// it keeps `to-ops` and declares `to-legal` with another acceptor.
fn marked_run() -> Authority {
    let mut machine = declared_run();
    assert_eq!(
        judged(&mut machine, 2, &[(TO_OPS, true), (TO_LEGAL_MAX, true)]),
        Verdict::Step
    );
    assert_eq!(
        give(&mut machine, Input::MarkApply),
        vec![Effect::RecordWriteRequested { revision: 2 }]
    );
    machine
}

// ---------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------

#[test]
fn the_run_is_opened_once() {
    let machine = Authority::new();
    assert_eq!(phase(&machine), Phase::Closed);
    assert_eq!(machine.state().record, Reading::NotRead);
    assert_eq!(machine.state().launch, Standing::Absent);

    let speaks = speaking(7);
    assert_eq!(phase(&speaks), Phase::Idle);
    assert!(speaks.state().speaks && speaks.state().keeps_document);
    assert_eq!(speaks.state().withdrawn_limit, 7);

    let mut silent = candidate();
    assert_eq!(phase(&silent), Phase::Candidate);
    assert!(!silent.state().speaks && silent.state().keeps_document);

    // Opened again, in whatever phase: no input of the lifecycle.
    let again = Input::Open {
        speaks: true,
        keeps_document: false,
        withdrawn_limit: 0,
    };
    invalid(&mut silent, again.clone(), Invalid::AlreadyOpened);
    let mut reading = speaking(2);
    taken(&mut reading, Input::BeginRecordRead);
    invalid(&mut reading, again.clone(), Invalid::AlreadyOpened);
    let mut marked = marked_run();
    invalid(&mut marked, again, Invalid::AlreadyOpened);
}

#[test]
fn a_read_exchanges_the_whole_table_for_the_record() {
    let mut machine = speaking(2);
    let answered = read(
        &mut machine,
        2,
        &[
            adopt(TO_OPS, 1, None),
            adopt(TO_LEGAL, 1, Some(2)),
            settled("gone", 1),
        ],
    );
    assert_eq!(answered, vec![Effect::RecordAdopted { revision: 2 }]);
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Idle);
    assert_eq!(state.record, Reading::Read);
    assert_eq!(state.revision, 2);
    assert_eq!(state.in_force_set, set(&["to-ops@1"]));
    assert_eq!(state.withdrawn_set, set(&["to-legal@1"]));
    assert_eq!(state.row_withdrawn_at.get("to-legal@1"), Some(&2));
    assert_eq!(
        state.in_force_row.get("to-ops"),
        Some(&"to-ops@1".to_string())
    );
    assert_eq!(state.settled_generation.get("gone"), Some(&1));
    assert_eq!(state.settled_generation.len(), 1);

    // The next read begins with no table and takes what it is handed: a
    // record with no document is a table at revision 0.
    taken(&mut machine, Input::BeginRecordRead);
    assert_eq!(phase(&machine), Phase::Reading);
    assert_eq!(machine.state().record, Reading::NotRead);
    assert!(machine.state().row_pair.is_empty() && machine.state().settled_generation.is_empty());
    assert_eq!(
        give(
            &mut machine,
            Input::EndRecordRead {
                revision: 0,
                readable: true
            }
        ),
        vec![Effect::RecordAdopted { revision: 0 }]
    );
    assert_eq!(machine.state().record, Reading::Read);
    assert!(machine.state().in_force_set.is_empty());

    // The inputs of a read have their order.
    invalid(&mut machine, adopt(TO_OPS, 1, None), Invalid::OutOfOrder);
    invalid(&mut machine, settled("gone", 1), Invalid::OutOfOrder);
    invalid(
        &mut machine,
        Input::EndRecordRead {
            revision: 0,
            readable: true,
        },
        Invalid::OutOfOrder,
    );
    taken(&mut machine, Input::BeginRecordRead);
    invalid(&mut machine, Input::BeginRecordRead, Invalid::OutOfOrder);
    invalid(
        &mut Authority::new(),
        Input::BeginRecordRead,
        Invalid::OutOfOrder,
    );
}

#[test]
fn a_record_that_is_no_table_is_held_unreadable_and_puts_no_row_in_force() {
    let other_authority = Row {
        acceptor: "max",
        ..TO_OPS
    };
    let cases: Vec<(&str, u64, bool, Vec<Input>)> = vec![
        ("a document this release does not read", 0, false, vec![]),
        (
            "two rows in force for one pair id",
            2,
            true,
            vec![adopt(TO_OPS, 1, None), adopt(other_authority, 2, None)],
        ),
        (
            "one reference twice",
            2,
            true,
            vec![adopt(TO_OPS, 1, Some(2)), adopt(TO_OPS, 1, Some(2))],
        ),
        (
            "a row withdrawn at its own generation",
            2,
            true,
            vec![adopt(TO_OPS, 2, Some(2))],
        ),
        (
            "a row of no generation",
            2,
            true,
            vec![adopt(TO_OPS, 0, None)],
        ),
        (
            "a settled row that is also a row",
            2,
            true,
            vec![adopt(TO_OPS, 1, None), settled("to-ops", 1)],
        ),
        (
            "two settled entries for one pair id",
            2,
            true,
            vec![settled("gone", 1), settled("gone", 2)],
        ),
        (
            "a settled entry of no generation",
            2,
            true,
            vec![settled("gone", 0)],
        ),
        (
            "a settled entry later than the revision",
            2,
            true,
            vec![settled("gone", 3)],
        ),
        (
            "a row at its pair's settled generation, handed in after it",
            2,
            true,
            vec![settled("to-ops", 1), adopt(TO_OPS, 1, Some(2))],
        ),
        (
            "a generation later than the revision",
            2,
            true,
            vec![adopt(TO_OPS, 3, None)],
        ),
        (
            "a withdrawal later than the revision",
            2,
            true,
            vec![adopt(TO_OPS, 1, Some(3))],
        ),
    ];
    for (case, revision, readable, rows) in cases {
        // A run that holds marks from an apply, so that the read has
        // something to clear.
        let mut machine = declared_run();
        taken(&mut machine, Input::BeginRecordRead);
        for row in rows {
            taken(&mut machine, row);
        }
        assert_eq!(
            give(&mut machine, Input::EndRecordRead { revision, readable }),
            vec![Effect::RecordHeldUnreadable],
            "{case}"
        );
        let state = machine.state();
        assert_eq!(phase(&machine), Phase::Idle, "{case}");
        assert_eq!(state.record, Reading::Unreadable, "{case}");
        assert_eq!(state.revision, 0, "{case}");
        assert!(
            state.row_pair.is_empty() && state.in_force_set.is_empty(),
            "{case}"
        );
        assert!(state.withdrawn_set.is_empty(), "{case}");
        assert!(state.settled_generation.is_empty(), "{case}");
        assert!(
            state.accepting_seat.is_empty() && state.offering_seat.is_empty(),
            "{case}: no mark stands over no table"
        );

        // Nothing is applied or settled over it, no row is in force, and
        // the host may not ask to end a half.
        refused(&mut machine, begin_apply(1), Refusal::Unreadable);
        refused(
            &mut machine,
            Input::SettleWithdrawn {
                row: row_ref("to-ops", 1),
                sending_graph: Graph::Clear,
                receiving_graph: Graph::Clear,
            },
            Refusal::Unreadable,
        );
        asked(
            &mut machine,
            Input::ClassifyRow {
                row: row_ref("to-ops", 1),
            },
            Effect::RowNotInForce,
        );
        asked(
            &mut machine,
            sever("to-ops", 1),
            Effect::SeverMustNotBeAsked,
        );
        asked(
            &mut machine,
            Input::ClassifyOffer {
                mob: "ops".to_string(),
                name: "kim".to_string(),
                member_ref: member("ops", "kim"),
            },
            Effect::OfferNotApplied,
        );
        asked(&mut machine, Input::ClassifyTable, Effect::TableNotDeclared);
    }
}

#[test]
fn a_launch_that_speaks_for_no_composition_reads_once_and_changes_nothing() {
    let mut machine = candidate();
    // Before its read the launch's declaration is no input.
    invalid(&mut machine, begin_launch(1), Invalid::RecordNotRead);
    assert_eq!(
        read(&mut machine, 1, &[adopt(TO_OPS, 1, None)]),
        vec![Effect::RecordAdopted { revision: 1 }]
    );
    assert_eq!(phase(&machine), Phase::Candidate);
    assert_eq!(machine.state().record, Reading::Read);

    refused(
        &mut machine,
        Input::BeginRecordRead,
        Refusal::CandidateLaunch,
    );
    refused(&mut machine, begin_apply(2), Refusal::CandidateLaunch);
    refused(
        &mut machine,
        Input::BeginDeclaration {
            revision: 2,
            for_launch: false,
            another_gateways_row: true,
        },
        Refusal::RouteNotServed,
    );
    refused(
        &mut machine,
        Input::SettleWithdrawn {
            row: row_ref("to-ops", 1),
            sending_graph: Graph::Clear,
            receiving_graph: Graph::Clear,
        },
        Refusal::CandidateLaunch,
    );
    refused(
        &mut machine,
        Input::ClassifyChange {
            another_gateways_row: false,
        },
        Refusal::CandidateLaunch,
    );
    refused(
        &mut machine,
        Input::ClassifyChange {
            another_gateways_row: true,
        },
        Refusal::RouteNotServed,
    );

    // The row it read is listed and admits nothing.
    asked(
        &mut machine,
        Input::ClassifyRow {
            row: row_ref("to-ops", 1),
        },
        Effect::RowNotInForce,
    );
    asked(
        &mut machine,
        Input::ClassifyUse {
            pair: "to-ops".to_string(),
            row: row_ref("to-ops", 1),
            generation: 1,
            mob: "ops".to_string(),
            usage: Usage::CarriedIn,
            member: String::new(),
            counterpart: "ana".to_string(),
            member_ref: String::new(),
            seat: String::new(),
        },
        Effect::UseNotAdmitted,
    );
    asked(
        &mut machine,
        Input::ClassifyOffer {
            mob: "ops".to_string(),
            name: "kim".to_string(),
            member_ref: member("ops", "kim"),
        },
        Effect::OfferNotApplied,
    );
    asked(
        &mut machine,
        sever("to-ops", 1),
        Effect::SeverMustNotBeAsked,
    );
    asked(&mut machine, Input::ClassifyTable, Effect::TableNotDeclared);

    // A load marks nobody and forgets nothing here.
    let before = machine.state().clone();
    taken(
        &mut machine,
        Input::MobLoadBegan {
            mob: "ops".to_string(),
        },
    );
    taken(
        &mut machine,
        Input::MobLoaded {
            mob: "ops".to_string(),
        },
    );
    assert_eq!(machine.state(), &before);

    // Its declaration is taken once and applies nothing.
    assert_eq!(
        give(&mut machine, begin_launch(2)),
        vec![Effect::LaunchStandingSet {
            standing: Standing::NotAppliedByACandidate
        }]
    );
    assert_eq!(phase(&machine), Phase::Candidate);
    assert_eq!(machine.state().launch_revision, Some(2));
    assert_eq!(machine.state().revision, 1);
    invalid(&mut machine, begin_launch(2), Invalid::LaunchAlreadyTaken);

    // Over a record that is no table it applies nothing either.
    let mut unreadable = candidate();
    taken(&mut unreadable, Input::BeginRecordRead);
    assert_eq!(
        give(
            &mut unreadable,
            Input::EndRecordRead {
                revision: 0,
                readable: false
            }
        ),
        vec![Effect::RecordHeldUnreadable]
    );
    assert_eq!(phase(&unreadable), Phase::Candidate);
    assert_eq!(
        give(&mut unreadable, begin_launch(1)),
        vec![Effect::LaunchStandingSet {
            standing: Standing::NotApplied
        }]
    );
    assert_eq!(phase(&unreadable), Phase::Candidate);

    // A declaration with a row of another gateway refuses the launch.
    let mut refused_launch = candidate();
    assert_eq!(
        give(
            &mut refused_launch,
            Input::BeginDeclaration {
                revision: 1,
                for_launch: true,
                another_gateways_row: true,
            }
        ),
        vec![Effect::LaunchRefused {
            reason: WorkExchangeLaunchRefusal::RouteNotServed
        }]
    );
    assert_eq!(phase(&refused_launch), Phase::Refused);
}

#[test]
fn an_apply_is_refused_in_the_order_of_its_checks() {
    let with_another_gateway = Input::BeginDeclaration {
        revision: 3,
        for_launch: false,
        another_gateways_row: true,
    };

    // A row of another gateway first, before anything is read.
    let mut unread = speaking(2);
    refused(
        &mut unread,
        with_another_gateway.clone(),
        Refusal::RouteNotServed,
    );
    invalid(&mut unread, begin_apply(3), Invalid::RecordNotRead);

    // Then records that keep nothing.
    let mut keeps_nothing = Authority::new();
    taken(
        &mut keeps_nothing,
        Input::Open {
            speaks: true,
            keeps_document: false,
            withdrawn_limit: 2,
        },
    );
    read(&mut keeps_nothing, 2, &[adopt(TO_OPS, 1, None)]);
    refused(
        &mut keeps_nothing,
        with_another_gateway,
        Refusal::RouteNotServed,
    );
    refused(
        &mut keeps_nothing,
        begin_apply(3),
        Refusal::RecordsKeepNothing,
    );

    // Then the revision: none is no declaration, a lower one is a rollback.
    let mut machine = read_run(2, 2, &[adopt(TO_OPS, 1, None)]);
    invalid(&mut machine, begin_apply(0), Invalid::NoRevision);
    refused(&mut machine, begin_apply(1), Refusal::Rollback);

    // A declaration begins in an idle run only.
    taken(&mut machine, begin_apply(2));
    assert_eq!(phase(&machine), Phase::Declaring);
    invalid(&mut machine, begin_apply(3), Invalid::OutOfOrder);
    invalid(&mut Authority::new(), begin_apply(1), Invalid::OutOfOrder);
}

#[test]
fn a_declaration_steps_the_table_by_each_rows_authority() {
    let mut machine = read_run(2, 1, &[adopt(TO_OPS, 1, None), adopt(TO_LEGAL, 1, None)]);
    let table = machine.state().clone();

    taken(&mut machine, begin_apply(2));
    assert_eq!(phase(&machine), Phase::Declaring);
    assert_eq!(machine.state().staged_revision, 2);
    assert_eq!(
        machine.state().to_withdraw,
        set(&["to-legal@1", "to-ops@1"]),
        "every row in force is withdrawn unless the declaration keeps it"
    );

    // The same authority keeps its row and its generation.
    let kept = declare(&machine, TO_OPS, true);
    taken(&mut machine, kept.clone());
    assert_eq!(machine.state().to_withdraw, set(&["to-legal@1"]));
    assert!(machine.state().content_changed.is_empty());
    assert!(machine.state().staged_set.is_empty());
    invalid(&mut machine, kept, Invalid::PairDeclaredTwice);

    // A declared row names the pair's row in force as the shell read it.
    let mut stale = declare(&machine, TO_LEGAL_MAX, true);
    if let Input::DeclareRow { row, .. } = &mut stale {
        *row = row_ref("to-legal", 9);
    }
    invalid(&mut machine, stale, Invalid::RowReference);

    // Another authority for the pair starts a new generation, which is the
    // declaration's revision, and its row in force stays to be withdrawn.
    let staged = declare(&machine, TO_LEGAL_MAX, true);
    taken(&mut machine, staged);
    let state = machine.state();
    assert_eq!(state.staged_set, set(&["to-legal@2"]));
    assert_eq!(state.row_generation.get("to-legal@2"), Some(&2));
    assert_eq!(state.to_withdraw, set(&["to-legal@1"]));
    assert_eq!(state.staged_naming, set(&["legal/max"]));
    assert_eq!(state.staged_naming_mobs, set(&["legal"]));
    assert_eq!(
        state.in_force_set,
        set(&["to-legal@1", "to-ops@1"]),
        "nothing is in force by a declaration that is not written"
    );

    // A pair the table does not hold starts a new generation too. Its
    // acceptor is one a row already names: no member is newly named.
    let second_to_ops = Row {
        pair: "to-ops-too",
        offerers: &["ben"],
        ..TO_OPS
    };
    let new_pair = declare(&machine, second_to_ops, true);
    taken(&mut machine, new_pair);
    assert_eq!(
        machine.state().staged_set,
        set(&["to-legal@2", "to-ops-too@2"])
    );
    assert_eq!(machine.state().staged_naming, set(&["legal/max"]));

    // The reference of a new row names no row yet.
    let third = Row {
        pair: "third",
        ..TO_OPS
    };
    let mut known = declare(&machine, third, true);
    if let Input::DeclareRow { new_row, .. } = &mut known {
        *new_row = row_ref("to-ops", 1);
    }
    invalid(&mut machine, known, Invalid::RowReference);

    // The judgement changes nothing.
    asked(
        &mut machine,
        Input::JudgeDeclaration,
        Effect::DeclarationJudged {
            verdict: Verdict::Step,
        },
    );

    // Given up before its mark, the declaration leaves the table as read.
    taken(&mut machine, Input::AbandonDeclaration);
    assert_eq!(machine.state(), &table);
    invalid(&mut machine, Input::AbandonDeclaration, Invalid::OutOfOrder);
    invalid(&mut machine, Input::JudgeDeclaration, Invalid::OutOfOrder);
    let late = declare(&machine, TO_OPS, true);
    invalid(&mut machine, late, Invalid::OutOfOrder);

    // A kept row with other content is a step that marks the row.
    assert_eq!(
        judged(&mut machine, 2, &[(TO_OPS, false), (TO_LEGAL, true)]),
        Verdict::Step
    );
    assert_eq!(machine.state().content_changed, set(&["to-ops@1"]));
    assert!(machine.state().to_withdraw.is_empty());
    taken(&mut machine, Input::AbandonDeclaration);
    assert_eq!(machine.state(), &table);
}

#[test]
fn the_applied_revision_is_the_same_declaration_or_a_conflict() {
    let rows = [adopt(TO_OPS, 1, None), adopt(TO_LEGAL, 1, None)];
    let mut machine = read_run(2, 1, &rows);
    let table = machine.state().clone();

    // Fewer rows, another row, another authority, other content: each is a
    // conflict, pins nothing and is given up with the table as read.
    let third = Row {
        pair: "third",
        ..TO_OPS
    };
    let conflicts: [&[(Row, bool)]; 4] = [
        &[(TO_OPS, true)],
        &[(TO_OPS, true), (TO_LEGAL, true), (third, true)],
        &[(TO_OPS, true), (TO_LEGAL_MAX, true)],
        &[(TO_OPS, false), (TO_LEGAL, true)],
    ];
    for declared in conflicts {
        assert_eq!(
            judged(&mut machine, 1, declared),
            Verdict::Conflict,
            "{declared:?}"
        );
        assert!(
            machine.state().staged_set.is_empty(),
            "nothing is staged at the applied revision"
        );
        invalid(&mut machine, four_seats().pin(), Invalid::NotUnchanged);
        invalid(&mut machine, Input::MarkApply, Invalid::NotAStep);
        taken(&mut machine, Input::AbandonDeclaration);
        assert_eq!(machine.state(), &table, "{declared:?}");
    }

    // The same rows: nothing is written, and the apply pins the seats it
    // read. A seat is kept only for a member a row names, whose mob was not
    // loaded again between the read and the pin.
    assert_eq!(
        judged(&mut machine, 1, &[(TO_OPS, true), (TO_LEGAL, true)]),
        Verdict::Unchanged
    );
    invalid(&mut machine, Input::MarkApply, Invalid::NotAStep);
    let seats = Seats::default()
        .accepting("ops", "kim", "seat-kim")
        // `legal` was loaded again after the read.
        .accepting("legal", "lee", "seat-lee")
        // No row names `nat` as its acceptor.
        .accepting("ops", "nat", "seat-nat")
        .offering("sales", "ana", "seat-ana")
        // Every member of `sales` may offer under `to-legal`.
        .offering("sales", "ben", "seat-ben")
        // `ops` offers under no row.
        .offering("ops", "kim", "seat-kim")
        .loads("ops", 1, 1)
        .loads("legal", 1, 2)
        .loads("sales", 3, 3);
    assert_eq!(
        give(&mut machine, seats.pin()),
        vec![Effect::ApplyAnswered {
            outcome: WorkExchangeApplyOutcome::Unchanged,
            accepting: marks(&[("ops/kim", "seat-kim")]),
            offering: marks(&[("sales/ana", "seat-ana"), ("sales/ben", "seat-ben")]),
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Idle);
    assert_eq!(
        state.pinned_revision, 1,
        "the apply answered at the table's revision"
    );
    assert_eq!(state.revision, 1);
    assert_eq!(state.accepting_seat, marks(&[("ops/kim", "seat-kim")]));
    assert_eq!(
        state.accepting_name.get("ops/kim"),
        Some(&"kim".to_string())
    );
    assert_eq!(state.accepting_mob.get("ops/kim"), Some(&"ops".to_string()));

    // Every apply that answers replaces all marks. A seat whose mob has no
    // load number at the pin is not kept.
    assert_eq!(
        judged(&mut machine, 1, &[(TO_OPS, true), (TO_LEGAL, true)]),
        Verdict::Unchanged
    );
    let unnumbered = Seats::default()
        .accepting("ops", "kim", "seat-kim")
        .offering("sales", "ana", "seat-ana");
    assert_eq!(
        give(&mut machine, unnumbered.pin()),
        vec![Effect::ApplyAnswered {
            outcome: WorkExchangeApplyOutcome::Unchanged,
            accepting: BTreeMap::new(),
            offering: BTreeMap::new(),
        }]
    );
    assert!(machine.state().accepting_seat.is_empty());
    assert!(machine.state().offering_seat.is_empty());

    invalid(&mut machine, four_seats().pin(), Invalid::OutOfOrder);
}

#[test]
fn an_apply_marks_its_rows_before_the_write_and_swaps_when_it_is_written() {
    let mut machine = declared_run();
    asked(
        &mut machine,
        Input::ClassifyRow {
            row: row_ref("to-legal", 1),
        },
        Effect::RowInForce { revision: 1 },
    );

    assert_eq!(
        judged(&mut machine, 2, &[(TO_OPS, true), (TO_LEGAL_MAX, true)]),
        Verdict::Step
    );
    invalid(&mut machine, four_seats().pin(), Invalid::NotUnchanged);
    invalid(&mut machine, Input::ConcludeLaunch, Invalid::OutOfOrder);
    assert_eq!(
        give(&mut machine, Input::MarkApply),
        vec![Effect::RecordWriteRequested { revision: 2 }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Marked);
    assert_eq!(state.marked_rows, set(&["to-legal@1"]));
    assert_eq!(state.naming, set(&["legal/max"]));
    assert_eq!(state.naming_mobs, set(&["legal"]));
    assert_eq!(
        state.revision, 1,
        "nothing is swapped before the write ends"
    );
    assert_eq!(state.in_force_set, set(&["to-legal@1", "to-ops@1"]));

    // The marked row is not decided, the kept row is in force, the new row
    // is not in force yet; nothing is decided for any name of the mob the
    // apply names a new acceptor in.
    asked(
        &mut machine,
        Input::ClassifyRow {
            row: row_ref("to-legal", 1),
        },
        Effect::RowPending,
    );
    asked(
        &mut machine,
        Input::ClassifyRow {
            row: row_ref("to-ops", 1),
        },
        Effect::RowInForce { revision: 1 },
    );
    asked(
        &mut machine,
        Input::ClassifyRow {
            row: row_ref("to-legal", 2),
        },
        Effect::RowNotInForce,
    );
    for name in ["lee", "max", "nobody"] {
        asked(
            &mut machine,
            Input::ClassifyOffer {
                mob: "legal".to_string(),
                name: name.to_string(),
                member_ref: member("legal", name),
            },
            Effect::OfferNotKnown,
        );
    }
    asked(
        &mut machine,
        Input::ClassifyOffer {
            mob: "ops".to_string(),
            name: "kim".to_string(),
            member_ref: member("ops", "kim"),
        },
        Effect::OfferAppliedInThisLoad {
            seat: "seat-kim".to_string(),
        },
    );
    invalid(&mut machine, Input::MarkApply, Invalid::OutOfOrder);
    invalid(&mut machine, Input::LaunchWritten, Invalid::OutOfOrder);
    invalid(&mut machine, Input::AbandonDeclaration, Invalid::OutOfOrder);

    // Written: the swap and the pin are one transition.
    let seats = Seats::default()
        .accepting("ops", "kim", "seat-kim-2")
        .accepting("legal", "max", "seat-max")
        // The withdrawn row still names `lee`.
        .accepting("legal", "lee", "seat-lee")
        .offering("sales", "ana", "seat-ana")
        .loads("ops", 1, 1)
        .loads("legal", 1, 1)
        .loads("sales", 3, 3);
    assert_eq!(
        give(&mut machine, seats.written()),
        vec![Effect::ApplyAnswered {
            outcome: WorkExchangeApplyOutcome::Applied,
            accepting: marks(&[
                ("legal/lee", "seat-lee"),
                ("legal/max", "seat-max"),
                ("ops/kim", "seat-kim-2"),
            ]),
            offering: marks(&[("sales/ana", "seat-ana")]),
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Idle);
    assert_eq!(state.revision, 2);
    assert_eq!(state.in_force_set, set(&["to-legal@2", "to-ops@1"]));
    assert_eq!(state.withdrawn_set, set(&["to-legal@1"]));
    assert_eq!(state.row_withdrawn_at.get("to-legal@1"), Some(&2));
    assert_eq!(
        state.in_force_row.get("to-legal"),
        Some(&"to-legal@2".to_string())
    );
    assert_eq!(
        state.row_generation.get("to-ops@1"),
        Some(&1),
        "a kept row keeps its generation"
    );
    assert!(state.marked_rows.is_empty() && state.naming.is_empty());
    assert!(state.naming_mobs.is_empty() && state.staged_set.is_empty());
    assert_eq!(state.staged_revision, 0);

    asked(
        &mut machine,
        Input::ClassifyRow {
            row: row_ref("to-legal", 1),
        },
        Effect::RowNotInForce,
    );
    asked(
        &mut machine,
        Input::ClassifyRow {
            row: row_ref("to-legal", 2),
        },
        Effect::RowInForce { revision: 2 },
    );
    asked(
        &mut machine,
        Input::ClassifyOffer {
            mob: "legal".to_string(),
            name: "max".to_string(),
            member_ref: member("legal", "max"),
        },
        Effect::OfferAppliedInThisLoad {
            seat: "seat-max".to_string(),
        },
    );
    invalid(&mut machine, four_seats().written(), Invalid::OutOfOrder);
}

#[test]
fn a_write_known_not_to_have_written_clears_the_apply_and_one_of_no_known_outcome_keeps_its_marks()
{
    // Known not to have written: the run is as it was before the apply.
    let before = declared_run();
    let mut machine = marked_run();
    assert_eq!(
        give(&mut machine, Input::ApplyNotWritten),
        vec![Effect::ApplyEnded {
            end: WorkExchangeWriteEnd::NotWritten
        }]
    );
    assert_eq!(machine.state(), before.state());
    invalid(&mut machine, Input::ApplyNotWritten, Invalid::OutOfOrder);
    invalid(
        &mut machine,
        Input::ApplyOutcomeNotKnown,
        Invalid::OutOfOrder,
    );

    // No known outcome: the marked row and the newly named member stand,
    // and "not known" for the whole mob ends with the write.
    let mut machine = marked_run();
    assert_eq!(
        give(&mut machine, Input::ApplyOutcomeNotKnown),
        vec![Effect::ApplyEnded {
            end: WorkExchangeWriteEnd::OutcomeNotKnown
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Unresolved);
    assert_eq!(state.marked_rows, set(&["to-legal@1"]));
    assert_eq!(state.naming, set(&["legal/max"]));
    assert!(state.naming_mobs.is_empty());
    assert_eq!(state.revision, 1);
    asked(
        &mut machine,
        Input::ClassifyRow {
            row: row_ref("to-legal", 1),
        },
        Effect::RowPending,
    );
    // The member the write may have named is not known until the record
    // is read again; a member a standing row names is answered from its
    // mark.
    asked(
        &mut machine,
        Input::ClassifyOffer {
            mob: "legal".to_string(),
            name: "max".to_string(),
            member_ref: member("legal", "max"),
        },
        Effect::OfferNotKnown,
    );
    asked(
        &mut machine,
        Input::ClassifyOffer {
            mob: "legal".to_string(),
            name: "lee".to_string(),
            member_ref: member("legal", "lee"),
        },
        Effect::OfferAppliedInThisLoad {
            seat: "seat-lee".to_string(),
        },
    );

    // No change begins over it; a change may begin by reading the record.
    invalid(&mut machine, begin_apply(3), Invalid::OutOfOrder);
    invalid(
        &mut machine,
        Input::SettleWithdrawn {
            row: row_ref("to-legal", 1),
            sending_graph: Graph::Clear,
            receiving_graph: Graph::Clear,
        },
        Invalid::OutOfOrder,
    );
    asked(
        &mut machine,
        Input::ClassifyChange {
            another_gateways_row: false,
        },
        Effect::ChangeMayBegin,
    );

    // The read clears what the apply marked and takes the record as it is:
    // here the write had written.
    assert_eq!(
        read(
            &mut machine,
            2,
            &[
                adopt(TO_OPS, 1, None),
                adopt(TO_LEGAL, 1, Some(2)),
                adopt(TO_LEGAL_MAX, 2, None),
            ],
        ),
        vec![Effect::RecordAdopted { revision: 2 }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Idle);
    assert!(state.marked_rows.is_empty() && state.naming.is_empty());
    assert!(state.staged_set.is_empty() && state.to_withdraw.is_empty());
    assert_eq!(state.staged_revision, 0);
    assert_eq!(state.in_force_set, set(&["to-legal@2", "to-ops@1"]));
    // The apply of this run answered at revision 1: the table read back at
    // revision 2 is not one this run declared, so it puts no row in force.
    assert_eq!(state.pinned_revision, 1);
    asked(
        &mut machine,
        Input::ClassifyRow {
            row: row_ref("to-legal", 2),
        },
        Effect::RowNotInForce,
    );
    asked(&mut machine, Input::ClassifyTable, Effect::TableNotDeclared);
    // No apply pinned a seat for the member the write named.
    asked(
        &mut machine,
        Input::ClassifyOffer {
            mob: "legal".to_string(),
            name: "max".to_string(),
            member_ref: member("legal", "max"),
        },
        Effect::OfferNotApplied,
    );
}

#[test]
fn a_new_row_is_refused_over_too_many_withdrawn_rows_and_a_removal_never_is() {
    let old = Row {
        pair: "old",
        ..TO_OPS
    };
    let rows = [
        adopt(old, 1, Some(2)),
        adopt(TO_OPS, 1, None),
        adopt(TO_LEGAL, 1, None),
    ];
    let mut machine = read_run(1, 3, &rows);
    let table = machine.state().clone();

    // One withdrawn row stands and the declaration withdraws two more to
    // put a new one in force: over the limit of one.
    assert_eq!(
        judged(&mut machine, 4, &[(TO_LEGAL_MAX, true)]),
        Verdict::TooManyWithdrawn
    );
    invalid(&mut machine, Input::MarkApply, Invalid::NotAStep);
    taken(&mut machine, Input::AbandonDeclaration);
    assert_eq!(machine.state(), &table);

    // Within the limit it is a step: both rows are kept and one is new.
    let mut roomy = read_run(2, 3, &rows);
    let new_pair = Row {
        pair: "new",
        ..TO_OPS
    };
    assert_eq!(
        judged(
            &mut roomy,
            4,
            &[(TO_OPS, true), (TO_LEGAL, true), (new_pair, true)]
        ),
        Verdict::Step
    );

    // A declaration that puts no row in force is never refused.
    assert_eq!(judged(&mut machine, 4, &[]), Verdict::Step);
    assert_eq!(
        give(&mut machine, Input::MarkApply),
        vec![Effect::RecordWriteRequested { revision: 4 }]
    );
    assert_eq!(
        machine.state().marked_rows,
        set(&["to-legal@1", "to-ops@1"])
    );
    assert_eq!(
        give(&mut machine, Seats::default().written()),
        vec![Effect::ApplyAnswered {
            outcome: WorkExchangeApplyOutcome::Applied,
            accepting: BTreeMap::new(),
            offering: BTreeMap::new(),
        }]
    );
    let state = machine.state();
    assert_eq!(state.revision, 4);
    assert!(state.in_force_set.is_empty() && state.in_force_row.is_empty());
    assert_eq!(
        state.withdrawn_set,
        set(&["old@1", "to-legal@1", "to-ops@1"])
    );
    assert_eq!(state.row_withdrawn_at.get("old@1"), Some(&2));
    assert_eq!(state.row_withdrawn_at.get("to-ops@1"), Some(&4));
}

#[test]
fn the_declaration_a_launch_carried_gets_one_standing() {
    let launch_standing =
        |machine: &mut Authority, input: Input| match give(machine, input).as_slice() {
            [Effect::LaunchStandingSet { standing }] => *standing,
            other => panic!("a standing of the launch's declaration, got {other:?}"),
        };

    // None was carried.
    assert_eq!(speaking(2).state().launch, Standing::Absent);
    assert_eq!(speaking(2).state().launch_revision, None);

    // Before the record is read, and without a revision: no input.
    let mut unread = speaking(2);
    invalid(&mut unread, begin_launch(1), Invalid::RecordNotRead);
    let mut machine = read_run(2, 2, &[adopt(TO_OPS, 1, None)]);
    invalid(&mut machine, begin_launch(0), Invalid::NoRevision);

    // Older than the applied declaration, which stands.
    assert_eq!(
        launch_standing(&mut machine, begin_launch(1)),
        Standing::OlderThanApplied
    );
    assert_eq!(phase(&machine), Phase::Idle);
    assert_eq!(machine.state().launch_revision, Some(1));
    asked(&mut machine, Input::ClassifyTable, Effect::TableNotDeclared);
    asked(
        &mut machine,
        Input::ClassifyRow {
            row: row_ref("to-ops", 1),
        },
        Effect::RowNotInForce,
    );
    // It is taken once.
    invalid(&mut machine, begin_launch(3), Invalid::LaunchAlreadyTaken);

    // Over a record that is no table: not applied.
    let mut unreadable = speaking(2);
    taken(&mut unreadable, Input::BeginRecordRead);
    give(
        &mut unreadable,
        Input::EndRecordRead {
            revision: 0,
            readable: false,
        },
    );
    assert_eq!(
        launch_standing(&mut unreadable, begin_launch(1)),
        Standing::NotApplied
    );
    assert_eq!(phase(&unreadable), Phase::Idle);

    // The applied declaration: the run declared the table, and its rows
    // admit uses.
    let mut same = read_run(2, 2, &[adopt(TO_OPS, 1, None)]);
    taken(&mut same, begin_launch(2));
    let row = declare(&same, TO_OPS, true);
    taken(&mut same, row);
    // The launch's declaration is neither given up, marked nor pinned.
    invalid(&mut same, Input::AbandonDeclaration, Invalid::OutOfOrder);
    invalid(&mut same, Input::MarkApply, Invalid::OutOfOrder);
    invalid(&mut same, four_seats().pin(), Invalid::OutOfOrder);
    assert_eq!(
        launch_standing(&mut same, Input::ConcludeLaunch),
        Standing::SameAsApplied
    );
    assert_eq!(phase(&same), Phase::Idle);
    assert_eq!(same.state().pinned_revision, 0, "no apply answered");
    asked(
        &mut same,
        Input::ClassifyTable,
        Effect::TableDeclared { revision: 2 },
    );
    asked(
        &mut same,
        Input::ClassifyRow {
            row: row_ref("to-ops", 1),
        },
        Effect::RowInForce { revision: 2 },
    );
    invalid(&mut same, Input::ConcludeLaunch, Invalid::OutOfOrder);

    // The applied revision with another row: a conflict; the table stands
    // and this run did not declare it.
    let mut conflict = read_run(2, 2, &[adopt(TO_OPS, 1, None)]);
    let table = conflict.state().clone();
    taken(&mut conflict, begin_launch(2));
    let row = declare(&conflict, TO_LEGAL, true);
    taken(&mut conflict, row);
    assert_eq!(
        launch_standing(&mut conflict, Input::ConcludeLaunch),
        Standing::ConflictsWithApplied
    );
    assert_eq!(conflict.state().in_force_set, table.in_force_set);
    assert_eq!(conflict.state().row_pair, table.row_pair);
    assert_eq!(conflict.state().staged_revision, 0);
    assert!(conflict.state().to_withdraw.is_empty() && !conflict.state().declaration_differs);
    asked(
        &mut conflict,
        Input::ClassifyTable,
        Effect::TableNotDeclared,
    );

    // A higher revision over too many withdrawn rows: nothing is applied.
    let mut too_many = read_run(0, 2, &[adopt(TO_OPS, 1, None)]);
    let table = too_many.state().clone();
    taken(&mut too_many, begin_launch(3));
    let row = declare(&too_many, TO_LEGAL, true);
    taken(&mut too_many, row);
    assert_eq!(
        launch_standing(&mut too_many, Input::ConcludeLaunch),
        Standing::TooManyWithdrawn
    );
    assert_eq!(too_many.state().row_pair, table.row_pair);
    assert_eq!(too_many.state().in_force_set, table.in_force_set);
    assert!(too_many.state().staged_set.is_empty());
    assert_eq!(too_many.state().revision, 2);
}

#[test]
fn a_launch_applies_a_newer_declaration_by_its_record_or_is_refused() {
    /// A run over a record with no document whose launch declared
    /// `to-ops` at revision 1 and is inside its record's write.
    fn launching() -> Authority {
        let mut machine = read_run(2, 0, &[]);
        taken(&mut machine, begin_launch(1));
        let row = declare(&machine, TO_OPS, true);
        taken(&mut machine, row);
        assert_eq!(
            give(&mut machine, Input::ConcludeLaunch),
            vec![Effect::RecordWriteRequested { revision: 1 }]
        );
        assert_eq!(phase(&machine), Phase::Marked);
        // The launch marks as an apply does: it changes no row here, and
        // names `kim` of `ops` newly.
        assert!(machine.state().marked_rows.is_empty());
        assert_eq!(machine.state().naming, set(&["ops/kim"]));
        assert_eq!(machine.state().naming_mobs, set(&["ops"]));
        machine
    }

    // Written: applied. The table is swapped, what the launch marked is
    // cleared, no seat is pinned, and the launch's declaration stands as
    // the applied one.
    let mut machine = launching();
    asked(
        &mut machine,
        Input::ClassifyOffer {
            mob: "ops".to_string(),
            name: "kim".to_string(),
            member_ref: member("ops", "kim"),
        },
        Effect::OfferNotKnown,
    );
    invalid(&mut machine, four_seats().written(), Invalid::OutOfOrder);
    assert_eq!(
        give(&mut machine, Input::LaunchWritten),
        vec![Effect::LaunchStandingSet {
            standing: Standing::Applied
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Idle);
    assert_eq!(state.revision, 1);
    assert_eq!(state.in_force_set, set(&["to-ops@1"]));
    assert_eq!(state.pinned_revision, 0, "no apply answered");
    assert!(state.accepting_seat.is_empty() && state.offering_seat.is_empty());
    assert!(state.marked_rows.is_empty() && state.naming.is_empty());
    assert!(state.naming_mobs.is_empty() && state.staged_naming.is_empty());
    asked(
        &mut machine,
        Input::ClassifyOffer {
            mob: "ops".to_string(),
            name: "kim".to_string(),
            member_ref: member("ops", "kim"),
        },
        Effect::OfferNotApplied,
    );
    asked(
        &mut machine,
        Input::ClassifyTable,
        Effect::TableDeclared { revision: 1 },
    );
    invalid(&mut machine, Input::LaunchWritten, Invalid::OutOfOrder);

    // Not recorded, or recorded with no known outcome: the launch is
    // refused, and that phase has no way out.
    for (end, reason) in [
        (
            Input::ApplyNotWritten,
            WorkExchangeLaunchRefusal::NotRecorded,
        ),
        (
            Input::ApplyOutcomeNotKnown,
            WorkExchangeLaunchRefusal::OutcomeNotKnown,
        ),
    ] {
        let mut machine = launching();
        assert_eq!(
            give(&mut machine, end),
            vec![Effect::LaunchRefused { reason }]
        );
        assert_eq!(phase(&machine), Phase::Refused);
        refused(
            &mut machine,
            Input::ClassifyRow {
                row: row_ref("to-ops", 1),
            },
            Refusal::NotOpen,
        );
        refused(&mut machine, Input::ClassifyTable, Refusal::NotOpen);
        refused(
            &mut machine,
            Input::MobLoaded {
                mob: "ops".to_string(),
            },
            Refusal::NotOpen,
        );
        invalid(&mut machine, Input::BeginRecordRead, Invalid::OutOfOrder);
        invalid(&mut machine, begin_apply(2), Invalid::OutOfOrder);
    }

    // A declaration with a row of another gateway refuses the launch.
    let mut machine = read_run(2, 0, &[]);
    assert_eq!(
        give(
            &mut machine,
            Input::BeginDeclaration {
                revision: 1,
                for_launch: true,
                another_gateways_row: true,
            }
        ),
        vec![Effect::LaunchRefused {
            reason: WorkExchangeLaunchRefusal::RouteNotServed
        }]
    );
    assert_eq!(phase(&machine), Phase::Refused);
}

#[test]
fn a_withdrawn_row_is_settled_only_where_no_graph_holds_an_open_half() {
    let settle = |sending_graph, receiving_graph| Input::SettleWithdrawn {
        row: row_ref("to-legal", 1),
        sending_graph,
        receiving_graph,
    };

    // Before the record is read: no input. Records that keep nothing
    // refuse it.
    let mut unread = speaking(2);
    invalid(
        &mut unread,
        settle(Graph::Clear, Graph::Clear),
        Invalid::RecordNotRead,
    );
    let mut keeps_nothing = Authority::new();
    taken(
        &mut keeps_nothing,
        Input::Open {
            speaks: true,
            keeps_document: false,
            withdrawn_limit: 2,
        },
    );
    read(&mut keeps_nothing, 2, &[adopt(TO_LEGAL, 1, Some(2))]);
    refused(
        &mut keeps_nothing,
        settle(Graph::Clear, Graph::Clear),
        Refusal::RecordsKeepNothing,
    );

    // A run with `to-ops` in force and `to-legal` withdrawn, which pinned
    // the four seats: the withdrawn row still names `lee` and lets `ben`
    // offer.
    let mut machine = read_run(2, 2, &[adopt(TO_OPS, 1, None), adopt(TO_LEGAL, 1, Some(2))]);
    pinned(&mut machine, &[TO_OPS], four_seats());
    assert_eq!(
        machine.state().accepting_seat,
        marks(&[("legal/lee", "seat-lee"), ("ops/kim", "seat-kim")])
    );
    assert_eq!(
        machine.state().offering_seat,
        marks(&[("sales/ana", "seat-ana"), ("sales/ben", "seat-ben")])
    );

    // Only a withdrawn row is settled.
    refused(
        &mut machine,
        Input::SettleWithdrawn {
            row: row_ref("to-ops", 1),
            sending_graph: Graph::Clear,
            receiving_graph: Graph::Clear,
        },
        Refusal::NoSuchWithdrawnRow,
    );
    refused(
        &mut machine,
        Input::SettleWithdrawn {
            row: row_ref("to-legal", 7),
            sending_graph: Graph::Clear,
            receiving_graph: Graph::Clear,
        },
        Refusal::NoSuchWithdrawnRow,
    );
    // An open half in either graph refuses it.
    refused(
        &mut machine,
        settle(Graph::HoldsOpen, Graph::Clear),
        Refusal::HoldsOpenHalf,
    );
    refused(
        &mut machine,
        settle(Graph::GoneWithItsMob, Graph::HoldsOpen),
        Refusal::HoldsOpenHalf,
    );

    // A settle whose write did not answer "written" settles nothing.
    assert_eq!(
        give(&mut machine, settle(Graph::Clear, Graph::GoneWithItsMob)),
        vec![Effect::SettleWriteRequested {
            row: row_ref("to-legal", 1)
        }]
    );
    assert_eq!(phase(&machine), Phase::Settling);
    assert_eq!(machine.state().settling, set(&["to-legal@1"]));
    invalid(
        &mut machine,
        settle(Graph::Clear, Graph::Clear),
        Invalid::OutOfOrder,
    );
    assert_eq!(
        give(
            &mut machine,
            Input::SettleNotSettled {
                end: WorkExchangeWriteEnd::OutcomeNotKnown
            }
        ),
        vec![Effect::SettleEnded {
            end: WorkExchangeWriteEnd::OutcomeNotKnown
        }]
    );
    assert_eq!(phase(&machine), Phase::Idle);
    assert!(machine.state().settling.is_empty());
    assert_eq!(machine.state().withdrawn_set, set(&["to-legal@1"]));

    // Written: the row leaves the table and stays as a settled row, and a
    // mark is kept only for a member another row still names.
    give(&mut machine, settle(Graph::Clear, Graph::Clear));
    asked(&mut machine, sever("to-legal", 1), Effect::SeverMayBeAsked);
    assert_eq!(
        give(&mut machine, Input::SettleWritten),
        vec![Effect::RowSettled]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Idle);
    assert!(state.withdrawn_set.is_empty() && state.row_withdrawn_at.is_empty());
    assert!(!state.row_pair.contains_key("to-legal@1"));
    assert_eq!(state.settled_generation.get("to-legal"), Some(&1));
    assert_eq!(state.settled_generation.len(), 1);
    assert_eq!(state.accepting_seat, marks(&[("ops/kim", "seat-kim")]));
    assert_eq!(state.offering_seat, marks(&[("sales/ana", "seat-ana")]));
    assert_eq!(state.in_force_set, set(&["to-ops@1"]));

    // The host may ask to end a half of a withdrawn or settled row only.
    asked(&mut machine, sever("to-legal", 1), Effect::SeverMayBeAsked);
    asked(
        &mut machine,
        sever("to-ops", 1),
        Effect::SeverMustNotBeAsked,
    );
    asked(&mut machine, sever("never", 1), Effect::SeverMustNotBeAsked);
    asked(
        &mut unread,
        sever("to-legal", 1),
        Effect::SeverMustNotBeAsked,
    );

    invalid(&mut machine, Input::SettleWritten, Invalid::OutOfOrder);
    invalid(
        &mut machine,
        Input::SettleNotSettled {
            end: WorkExchangeWriteEnd::NotWritten,
        },
        Invalid::OutOfOrder,
    );
}

#[test]
fn a_load_of_a_mob_forgets_every_mark_of_its_members() {
    let mut machine = declared_run();
    taken(
        &mut machine,
        Input::MobLoadBegan {
            mob: "sales".to_string(),
        },
    );
    assert!(machine.state().offering_seat.is_empty());
    assert!(machine.state().offering_mob.is_empty() && machine.state().offering_name.is_empty());
    assert_eq!(
        machine.state().accepting_seat,
        marks(&[("legal/lee", "seat-lee"), ("ops/kim", "seat-kim")])
    );
    assert_eq!(phase(&machine), Phase::Idle);

    taken(
        &mut machine,
        Input::MobLoaded {
            mob: "ops".to_string(),
        },
    );
    assert_eq!(
        machine.state().accepting_seat,
        marks(&[("legal/lee", "seat-lee")])
    );
    asked(
        &mut machine,
        Input::ClassifyOffer {
            mob: "ops".to_string(),
            name: "kim".to_string(),
            member_ref: member("ops", "kim"),
        },
        Effect::OfferNotApplied,
    );

    // Inside an apply's write a load forgets marks and leaves the phase.
    let mut marked = marked_run();
    taken(
        &mut marked,
        Input::MobLoadBegan {
            mob: "legal".to_string(),
        },
    );
    assert_eq!(phase(&marked), Phase::Marked);
    assert_eq!(
        marked.state().accepting_seat,
        marks(&[("ops/kim", "seat-kim")])
    );
    assert_eq!(marked.state().marked_rows, set(&["to-legal@1"]));

    // A run that is not opened has no marks to forget.
    for input in [
        Input::MobLoadBegan {
            mob: "ops".to_string(),
        },
        Input::MobLoaded {
            mob: "ops".to_string(),
        },
    ] {
        refused(&mut Authority::new(), input, Refusal::NotOpen);
    }
}

/// A use of `to-ops` at generation 1, as the shell asks it.
fn use_of(mob: &str, usage: Usage, asker: &str, counterpart: &str, seat: &str) -> Input {
    Input::ClassifyUse {
        pair: "to-ops".to_string(),
        row: row_ref("to-ops", 1),
        generation: 1,
        mob: mob.to_string(),
        usage,
        member: asker.to_string(),
        counterpart: counterpart.to_string(),
        member_ref: member(mob, asker),
        seat: seat.to_string(),
    }
}

#[test]
fn a_row_admits_a_use_only_in_a_run_that_declared_the_table() {
    let offers = use_of("sales", Usage::Offers, "ana", "kim", "seat-ana");
    let carried_in = use_of("ops", Usage::CarriedIn, "", "ana", "");

    // The record is read and this run did not declare its table: the row
    // is listed and admits nothing.
    let rows = [adopt(TO_OPS, 1, None), adopt(TO_LEGAL, 1, None)];
    let mut listed = read_run(2, 1, &rows);
    asked(&mut listed, Input::ClassifyTable, Effect::TableNotDeclared);
    asked(
        &mut listed,
        Input::ClassifyRow {
            row: row_ref("to-ops", 1),
        },
        Effect::RowNotInForce,
    );
    asked(&mut listed, carried_in.clone(), Effect::UseNotAdmitted);

    let mut machine = declared_run();
    asked(
        &mut machine,
        Input::ClassifyTable,
        Effect::TableDeclared { revision: 1 },
    );
    let admitted = Effect::UseAdmitted { generation: 1 };

    // A member's own offer: by a member the row names, to the row's
    // acceptor, from exactly the seat an apply marked.
    asked(&mut machine, offers.clone(), admitted.clone());
    asked(
        &mut machine,
        use_of("sales", Usage::Offers, "ana", "kim", "another-seat"),
        Effect::UseNotAdmitted,
    );
    asked(
        &mut machine,
        use_of("sales", Usage::Offers, "ben", "kim", "seat-ben"),
        Effect::UseNotAdmitted,
    );
    asked(
        &mut machine,
        use_of("sales", Usage::Offers, "ana", "max", "seat-ana"),
        Effect::UseNotAdmitted,
    );
    asked(
        &mut machine,
        use_of("legal", Usage::Offers, "ana", "kim", "seat-ana"),
        Effect::UseNotAdmitted,
    );

    // What the host carries needs no mark of a seat.
    asked(
        &mut machine,
        use_of("sales", Usage::CarriedBack, "ana", "kim", ""),
        admitted.clone(),
    );
    asked(
        &mut machine,
        use_of("sales", Usage::CarriedBack, "ben", "kim", ""),
        Effect::UseNotAdmitted,
    );
    asked(&mut machine, carried_in.clone(), admitted.clone());
    asked(
        &mut machine,
        use_of("ops", Usage::CarriedIn, "", "ben", ""),
        Effect::UseNotAdmitted,
    );
    asked(
        &mut machine,
        use_of("sales", Usage::CarriedIn, "", "ana", ""),
        Effect::UseNotAdmitted,
    );
    asked(
        &mut machine,
        use_of("ops", Usage::Holds, "kim", "ana", ""),
        admitted.clone(),
    );
    asked(
        &mut machine,
        use_of("ops", Usage::Holds, "nat", "ana", ""),
        Effect::UseNotAdmitted,
    );

    // Only the pair's row in force, at its generation.
    let mut another_generation = carried_in.clone();
    if let Input::ClassifyUse { generation, .. } = &mut another_generation {
        *generation = 2;
    }
    asked(&mut machine, another_generation, Effect::UseNotAdmitted);
    let mut another_row = carried_in.clone();
    if let Input::ClassifyUse { row, .. } = &mut another_row {
        *row = row_ref("to-ops", 2);
    }
    asked(&mut machine, another_row, Effect::UseNotAdmitted);
    let mut another_pair = carried_in.clone();
    if let Input::ClassifyUse { pair, .. } = &mut another_pair {
        *pair = "never".to_string();
    }
    asked(&mut machine, another_pair, Effect::UseNotAdmitted);

    // A row an apply marked is not decided, from the mark on.
    assert_eq!(
        judged(&mut machine, 2, &[(TO_OPS, false), (TO_LEGAL, true)]),
        Verdict::Step
    );
    asked(&mut machine, offers.clone(), admitted);
    give(&mut machine, Input::MarkApply);
    assert_eq!(machine.state().marked_rows, set(&["to-ops@1"]));
    asked(&mut machine, offers, Effect::UseUndecided { generation: 1 });
    asked(
        &mut machine,
        carried_in,
        Effect::UseUndecided { generation: 1 },
    );
    asked(
        &mut machine,
        use_of("sales", Usage::Offers, "ben", "kim", "seat-ben"),
        Effect::UseNotAdmitted,
    );

    // A row between a mob and itself admits nothing.
    let inner = Row {
        pair: "to-ops",
        offering_mob: "ops",
        offerers: &[],
        accepting_mob: "ops",
        acceptor: "kim",
    };
    let mut same_mob = read_run(2, 1, &[adopt(inner, 1, None)]);
    pinned(
        &mut same_mob,
        &[inner],
        Seats::default()
            .offering("ops", "nat", "seat-nat")
            .loads("ops", 1, 1),
    );
    asked(
        &mut same_mob,
        Input::ClassifyRow {
            row: row_ref("to-ops", 1),
        },
        Effect::RowInForce { revision: 1 },
    );
    asked(
        &mut same_mob,
        use_of("ops", Usage::Offers, "nat", "kim", "seat-nat"),
        Effect::UseNotAdmitted,
    );
    asked(
        &mut same_mob,
        use_of("ops", Usage::CarriedIn, "", "nat", ""),
        Effect::UseNotAdmitted,
    );
}

#[test]
fn an_offer_is_answered_from_the_mark_of_an_apply_in_this_load() {
    let offer_to = |mob: &str, name: &str| Input::ClassifyOffer {
        mob: mob.to_string(),
        name: name.to_string(),
        member_ref: member(mob, name),
    };

    // Before the record is read nothing is applied.
    let mut unread = speaking(2);
    asked(&mut unread, offer_to("ops", "kim"), Effect::OfferNotApplied);

    // Read and not pinned: declared and not applied, or not declared.
    let mut machine = read_run(2, 1, &[adopt(TO_OPS, 1, None), adopt(TO_LEGAL, 1, None)]);
    asked(
        &mut machine,
        offer_to("ops", "kim"),
        Effect::OfferNotApplied,
    );
    asked(
        &mut machine,
        offer_to("ops", "nat"),
        Effect::OfferNotDeclared,
    );
    asked(
        &mut machine,
        offer_to("sales", "kim"),
        Effect::OfferNotDeclared,
    );

    // Pinned by an apply made in this load of its mob.
    pinned(&mut machine, &[TO_OPS, TO_LEGAL], four_seats());
    asked(
        &mut machine,
        offer_to("ops", "kim"),
        Effect::OfferAppliedInThisLoad {
            seat: "seat-kim".to_string(),
        },
    );
    asked(
        &mut machine,
        offer_to("ops", "nat"),
        Effect::OfferNotDeclared,
    );

    // The reference names the member: a mark under it for another mob or
    // name is no mark of the asked member.
    asked(
        &mut machine,
        Input::ClassifyOffer {
            mob: "legal".to_string(),
            name: "lee".to_string(),
            member_ref: member("ops", "kim"),
        },
        Effect::OfferNotApplied,
    );
}

#[test]
fn a_table_read_at_another_revision_is_not_the_one_this_run_declared() {
    let carried_in = use_of("ops", Usage::CarriedIn, "", "ana", "");
    let to_ops = Input::ClassifyRow {
        row: row_ref("to-ops", 1),
    };
    let offer_to_kim = Input::ClassifyOffer {
        mob: "ops".to_string(),
        name: "kim".to_string(),
        member_ref: member("ops", "kim"),
    };
    let applied_at_kims_seat = Effect::OfferAppliedInThisLoad {
        seat: "seat-kim".to_string(),
    };

    // An apply answered at revision 1: this run declared that table.
    let mut machine = declared_run();
    assert_eq!(machine.state().pinned_revision, 1);
    asked(
        &mut machine,
        Input::ClassifyTable,
        Effect::TableDeclared { revision: 1 },
    );
    asked(
        &mut machine,
        carried_in.clone(),
        Effect::UseAdmitted { generation: 1 },
    );
    asked(
        &mut machine,
        offer_to_kim.clone(),
        applied_at_kims_seat.clone(),
    );

    // The record is read again and stands at revision 2: another writer
    // stepped it. `to-ops` is still in the table, and this run declared
    // nothing at revision 2.
    let stepped = [adopt(TO_OPS, 1, None), adopt(TO_LEGAL, 1, Some(2))];
    assert_eq!(
        read(&mut machine, 2, &stepped),
        vec![Effect::RecordAdopted { revision: 2 }]
    );
    assert_eq!(machine.state().in_force_set, set(&["to-ops@1"]));
    assert_eq!(
        machine.state().pinned_revision,
        1,
        "the apply answered at revision 1, whatever is read later"
    );
    asked(&mut machine, Input::ClassifyTable, Effect::TableNotDeclared);
    asked(&mut machine, to_ops.clone(), Effect::RowNotInForce);
    asked(&mut machine, carried_in.clone(), Effect::UseNotAdmitted);
    // "Applied" waits for the table: the seat is still pinned and the row
    // that names the member stood at that pin, and every use is refused,
    // so the offer is not answered as applied. It is not known until an
    // apply answers at the table's revision. A member no row names, and
    // one whose seat no apply pinned, are answered as before.
    assert_eq!(
        machine.state().accepting_seat.get("ops/kim"),
        Some(&"seat-kim".to_string())
    );
    asked(&mut machine, offer_to_kim.clone(), Effect::OfferNotKnown);
    asked(
        &mut machine,
        Input::ClassifyOffer {
            mob: "ops".to_string(),
            name: "nat".to_string(),
            member_ref: member("ops", "nat"),
        },
        Effect::OfferNotDeclared,
    );

    // An apply of the declaration applied at revision 2 answers at it: the
    // run declared this table too.
    let answered = pinned(
        &mut machine,
        &[TO_OPS],
        Seats::default()
            .accepting("ops", "kim", "seat-kim")
            .offering("sales", "ana", "seat-ana")
            .loads("ops", 1, 1)
            .loads("sales", 3, 3),
    );
    assert_eq!(
        answered,
        vec![Effect::ApplyAnswered {
            outcome: WorkExchangeApplyOutcome::Unchanged,
            accepting: marks(&[("ops/kim", "seat-kim")]),
            offering: marks(&[("sales/ana", "seat-ana")]),
        }]
    );
    assert_eq!(machine.state().pinned_revision, 2);
    asked(
        &mut machine,
        Input::ClassifyTable,
        Effect::TableDeclared { revision: 2 },
    );
    asked(&mut machine, offer_to_kim, applied_at_kims_seat);
    asked(
        &mut machine,
        to_ops.clone(),
        Effect::RowInForce { revision: 2 },
    );
    asked(
        &mut machine,
        carried_in.clone(),
        Effect::UseAdmitted { generation: 1 },
    );

    // The launch's declaration holds its revision the same way: applied at
    // revision 1, it declares no table read later at revision 2.
    let mut launched = read_run(2, 0, &[]);
    taken(&mut launched, begin_launch(1));
    let row = declare(&launched, TO_OPS, true);
    taken(&mut launched, row);
    give(&mut launched, Input::ConcludeLaunch);
    assert_eq!(
        give(&mut launched, Input::LaunchWritten),
        vec![Effect::LaunchStandingSet {
            standing: Standing::Applied
        }]
    );
    asked(
        &mut launched,
        Input::ClassifyTable,
        Effect::TableDeclared { revision: 1 },
    );
    assert_eq!(
        read(&mut launched, 2, &stepped),
        vec![Effect::RecordAdopted { revision: 2 }]
    );
    asked(
        &mut launched,
        Input::ClassifyTable,
        Effect::TableNotDeclared,
    );
    asked(&mut launched, to_ops, Effect::RowNotInForce);
    asked(&mut launched, carried_in, Effect::UseNotAdmitted);
}

#[test]
fn the_launch_marks_its_rows_and_its_newly_named_members_as_an_apply_does() {
    let offer_to = |mob: &str, name: &str| Input::ClassifyOffer {
        mob: mob.to_string(),
        name: name.to_string(),
        member_ref: member(mob, name),
    };
    let to_legal = |generation: u64| Input::ClassifyRow {
        row: row_ref("to-legal", generation),
    };
    // Uses of `to-legal` at generation 1: what the host carries in, and a
    // member's own offer from the seat an apply marked.
    let under_to_legal =
        |mob: &str, usage: Usage, asker: &str, counterpart: &str, seat: &str| Input::ClassifyUse {
            pair: "to-legal".to_string(),
            row: row_ref("to-legal", 1),
            generation: 1,
            mob: mob.to_string(),
            usage,
            member: asker.to_string(),
            counterpart: counterpart.to_string(),
            member_ref: member(mob, asker),
            seat: seat.to_string(),
        };
    let carried_in = under_to_legal("legal", Usage::CarriedIn, "", "ben", "");
    let offers = under_to_legal("sales", Usage::Offers, "ben", "lee", "seat-ben");

    // An apply declared the table at revision 1; the launch's declaration,
    // taken after it, is newer: it keeps `to-ops` and declares `to-legal`
    // with another acceptor.
    let mut machine = declared_run();
    asked(
        &mut machine,
        carried_in.clone(),
        Effect::UseAdmitted { generation: 1 },
    );
    asked(
        &mut machine,
        offers.clone(),
        Effect::UseAdmitted { generation: 1 },
    );
    taken(&mut machine, begin_launch(2));
    for row in [TO_OPS, TO_LEGAL_MAX] {
        let input = declare(&machine, row, true);
        taken(&mut machine, input);
    }
    asked(
        &mut machine,
        carried_in.clone(),
        Effect::UseAdmitted { generation: 1 },
    );
    assert_eq!(
        give(&mut machine, Input::ConcludeLaunch),
        vec![Effect::RecordWriteRequested { revision: 2 }]
    );

    // The mark, before the write: the row the launch withdraws and the
    // member it newly names.
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Marked);
    assert_eq!(state.marked_rows, set(&["to-legal@1"]));
    assert_eq!(state.naming, set(&["legal/max"]));
    assert_eq!(state.naming_mobs, set(&["legal"]));
    assert_eq!(state.revision, 1);
    assert_eq!(state.in_force_set, set(&["to-legal@1", "to-ops@1"]));

    // During the launch's write no use under the row it withdraws is
    // answered admitted, and nothing is decided for a name of the mob it
    // names a new acceptor in.
    asked(&mut machine, to_legal(1), Effect::RowPending);
    asked(
        &mut machine,
        carried_in.clone(),
        Effect::UseUndecided { generation: 1 },
    );
    asked(
        &mut machine,
        offers.clone(),
        Effect::UseUndecided { generation: 1 },
    );
    asked(
        &mut machine,
        Input::ClassifyRow {
            row: row_ref("to-ops", 1),
        },
        Effect::RowInForce { revision: 1 },
    );
    for name in ["lee", "max", "nobody"] {
        asked(&mut machine, offer_to("legal", name), Effect::OfferNotKnown);
    }
    asked(
        &mut machine,
        offer_to("ops", "kim"),
        Effect::OfferAppliedInThisLoad {
            seat: "seat-kim".to_string(),
        },
    );
    invalid(&mut machine, Input::MarkApply, Invalid::OutOfOrder);
    invalid(&mut machine, four_seats().written(), Invalid::OutOfOrder);

    // Written: the swap, and what the launch marked is cleared. The launch
    // pins no seat: the marks the apply left stand.
    assert_eq!(
        give(&mut machine, Input::LaunchWritten),
        vec![Effect::LaunchStandingSet {
            standing: Standing::Applied
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Idle);
    assert_eq!(state.revision, 2);
    assert_eq!(state.in_force_set, set(&["to-legal@2", "to-ops@1"]));
    assert_eq!(state.withdrawn_set, set(&["to-legal@1"]));
    assert!(state.marked_rows.is_empty() && state.naming.is_empty());
    assert!(state.naming_mobs.is_empty() && state.staged_set.is_empty());
    assert_eq!(
        state.accepting_seat,
        marks(&[("legal/lee", "seat-lee"), ("ops/kim", "seat-kim")])
    );
    asked(
        &mut machine,
        Input::ClassifyTable,
        Effect::TableDeclared { revision: 2 },
    );
    asked(&mut machine, to_legal(1), Effect::RowNotInForce);
    asked(
        &mut machine,
        to_legal(2),
        Effect::RowInForce { revision: 2 },
    );
    asked(&mut machine, carried_in, Effect::UseNotAdmitted);
    asked(&mut machine, offers, Effect::UseNotAdmitted);
    // No apply pinned a seat for the member the launch named, and the row
    // that named `lee` is withdrawn.
    asked(
        &mut machine,
        offer_to("legal", "max"),
        Effect::OfferNotApplied,
    );
    asked(
        &mut machine,
        offer_to("legal", "lee"),
        Effect::OfferNotDeclared,
    );
}

#[test]
fn a_withdrawn_row_names_nobody_for_a_new_offer() {
    let offer_to = |mob: &str, name: &str| Input::ClassifyOffer {
        mob: mob.to_string(),
        name: name.to_string(),
        member_ref: member(mob, name),
    };

    // The apply at revision 2 withdrew the row that names `lee`. The mark
    // of `lee` is kept, since the withdrawn row still names it.
    let mut machine = marked_run();
    let seats = Seats::default()
        .accepting("ops", "kim", "seat-kim")
        .accepting("legal", "max", "seat-max")
        .accepting("legal", "lee", "seat-lee")
        .offering("sales", "ana", "seat-ana")
        .loads("ops", 1, 1)
        .loads("legal", 1, 1)
        .loads("sales", 3, 3);
    give(&mut machine, seats.written());
    let state = machine.state();
    assert_eq!(state.withdrawn_set, set(&["to-legal@1"]));
    assert_eq!(
        state.accepting_seat.get("legal/lee"),
        Some(&"seat-lee".to_string()),
        "the mark is kept for the uses already under the withdrawn row"
    );

    // For a new offer the withdrawn row names nobody: "applied" does not
    // outlive the withdrawal.
    asked(
        &mut machine,
        offer_to("legal", "lee"),
        Effect::OfferNotDeclared,
    );
    asked(
        &mut machine,
        offer_to("legal", "max"),
        Effect::OfferAppliedInThisLoad {
            seat: "seat-max".to_string(),
        },
    );

    // A declaration that names `lee` again, under a new pair id, names it
    // newly: the withdrawn row does not count as a row that names it.
    let to_lee = Row {
        pair: "to-lee",
        ..TO_LEGAL
    };
    assert_eq!(
        judged(
            &mut machine,
            3,
            &[(TO_OPS, true), (TO_LEGAL_MAX, true), (to_lee, true)]
        ),
        Verdict::Step
    );
    assert_eq!(machine.state().staged_naming, set(&["legal/lee"]));
    assert_eq!(
        give(&mut machine, Input::MarkApply),
        vec![Effect::RecordWriteRequested { revision: 3 }]
    );
    assert_eq!(machine.state().naming, set(&["legal/lee"]));
    assert_eq!(machine.state().naming_mobs, set(&["legal"]));
    assert!(machine.state().marked_rows.is_empty());
    for name in ["lee", "max"] {
        asked(&mut machine, offer_to("legal", name), Effect::OfferNotKnown);
    }

    // A write of no known outcome may have named it: not known until the
    // record is read again, whatever mark the withdrawn row left it.
    assert_eq!(
        give(&mut machine, Input::ApplyOutcomeNotKnown),
        vec![Effect::ApplyEnded {
            end: WorkExchangeWriteEnd::OutcomeNotKnown
        }]
    );
    assert_eq!(
        machine.state().accepting_seat.get("legal/lee"),
        Some(&"seat-lee".to_string())
    );
    asked(
        &mut machine,
        offer_to("legal", "lee"),
        Effect::OfferNotKnown,
    );
    asked(
        &mut machine,
        offer_to("legal", "max"),
        Effect::OfferAppliedInThisLoad {
            seat: "seat-max".to_string(),
        },
    );
}

#[test]
fn an_offer_is_applied_only_by_a_row_that_stood_at_the_pin() {
    let offer_to = |mob: &str, name: &str| Input::ClassifyOffer {
        mob: mob.to_string(),
        name: name.to_string(),
        member_ref: member(mob, name),
    };
    let applied_at = |seat: &str| Effect::OfferAppliedInThisLoad {
        seat: seat.to_string(),
    };
    // `to-lee`: a new pair id that names `lee` of `legal` again.
    let to_lee = Row {
        pair: "to-lee",
        ..TO_LEGAL
    };
    // The apply at revision 2 withdrew the row that names `lee` and pinned
    // the seats it read: the mark of `lee` is kept for the withdrawn row.
    let pinned_at_two = || {
        let mut machine = marked_run();
        give(
            &mut machine,
            Seats::default()
                .accepting("ops", "kim", "seat-kim")
                .accepting("legal", "max", "seat-max")
                .accepting("legal", "lee", "seat-lee")
                .offering("sales", "ana", "seat-ana")
                .loads("ops", 1, 1)
                .loads("legal", 1, 1)
                .loads("sales", 3, 3)
                .written(),
        );
        assert_eq!(machine.state().pinned_revision, 2);
        assert_eq!(
            machine.state().accepting_seat.get("legal/lee"),
            Some(&"seat-lee".to_string())
        );
        machine
    };

    // One way: the launch's declaration, taken after that apply, names
    // `lee` again under a new pair id. The launch pins no seat, so the row
    // it puts in force was pinned by nobody: `lee` is declared and not
    // applied, whatever mark the withdrawn row left it.
    let mut machine = pinned_at_two();
    taken(&mut machine, begin_launch(3));
    for row in [TO_OPS, TO_LEGAL_MAX, to_lee] {
        let input = declare(&machine, row, true);
        taken(&mut machine, input);
    }
    assert_eq!(
        give(&mut machine, Input::ConcludeLaunch),
        vec![Effect::RecordWriteRequested { revision: 3 }]
    );
    assert_eq!(
        give(&mut machine, Input::LaunchWritten),
        vec![Effect::LaunchStandingSet {
            standing: Standing::Applied
        }]
    );
    assert_eq!(
        machine.state().in_force_set,
        set(&["to-lee@3", "to-legal@2", "to-ops@1"])
    );
    assert_eq!(
        machine.state().accepting_seat.get("legal/lee"),
        Some(&"seat-lee".to_string()),
        "the mark the withdrawn row left stands"
    );
    assert_eq!(machine.state().pinned_revision, 2);
    asked(
        &mut machine,
        offer_to("legal", "lee"),
        Effect::OfferNotApplied,
    );
    // A member a row that stood at the pin names is applied as before.
    asked(
        &mut machine,
        offer_to("legal", "max"),
        applied_at("seat-max"),
    );
    asked(&mut machine, offer_to("ops", "kim"), applied_at("seat-kim"));

    // The other way: an apply at revision 3 names `lee` again, its write
    // ends with no known outcome, and the record read back shows it had
    // written. No apply pinned a seat for the new row.
    let mut machine = pinned_at_two();
    assert_eq!(
        judged(
            &mut machine,
            3,
            &[(TO_OPS, true), (TO_LEGAL_MAX, true), (to_lee, true)]
        ),
        Verdict::Step
    );
    give(&mut machine, Input::MarkApply);
    give(&mut machine, Input::ApplyOutcomeNotKnown);
    assert_eq!(
        read(
            &mut machine,
            3,
            &[
                adopt(TO_OPS, 1, None),
                adopt(TO_LEGAL, 1, Some(2)),
                adopt(TO_LEGAL_MAX, 2, None),
                adopt(to_lee, 3, None),
            ],
        ),
        vec![Effect::RecordAdopted { revision: 3 }]
    );
    assert_eq!(
        machine.state().accepting_seat.get("legal/lee"),
        Some(&"seat-lee".to_string())
    );
    asked(
        &mut machine,
        offer_to("legal", "lee"),
        Effect::OfferNotApplied,
    );
    // The table read back at revision 3 is not one this run declared: a
    // member a row that stood at the pin names is not known until an
    // apply answers at that revision.
    asked(
        &mut machine,
        offer_to("legal", "max"),
        Effect::OfferNotKnown,
    );

    // The apply made again pins at revision 3: the row stood at that pin.
    assert_eq!(
        judged(
            &mut machine,
            3,
            &[(TO_OPS, true), (TO_LEGAL_MAX, true), (to_lee, true)]
        ),
        Verdict::Unchanged
    );
    give(
        &mut machine,
        Seats::default()
            .accepting("ops", "kim", "seat-kim")
            .accepting("legal", "max", "seat-max")
            .accepting("legal", "lee", "seat-lee-2")
            .offering("sales", "ana", "seat-ana")
            .loads("ops", 1, 1)
            .loads("legal", 1, 1)
            .loads("sales", 3, 3)
            .pin(),
    );
    assert_eq!(machine.state().pinned_revision, 3);
    asked(
        &mut machine,
        offer_to("legal", "lee"),
        applied_at("seat-lee-2"),
    );
}

#[test]
fn a_members_own_offer_is_admitted_only_under_a_row_that_stood_at_the_pin() {
    let under = |pair: &str,
                 generation: u64,
                 mob: &str,
                 usage: Usage,
                 asker: &str,
                 counterpart: &str,
                 seat: &str| Input::ClassifyUse {
        pair: pair.to_string(),
        row: row_ref(pair, generation),
        generation,
        mob: mob.to_string(),
        usage,
        member: asker.to_string(),
        counterpart: counterpart.to_string(),
        member_ref: member(mob, asker),
        seat: seat.to_string(),
    };
    // `to-lee`: a new pair id under which every member of `sales` may
    // offer to `lee` of `legal`.
    let to_lee = Row {
        pair: "to-lee",
        ..TO_LEGAL
    };
    let three_rows = [(TO_OPS, true), (TO_LEGAL_MAX, true), (to_lee, true)];
    let seats = || {
        Seats::default()
            .accepting("ops", "kim", "seat-kim")
            .accepting("legal", "max", "seat-max")
            .accepting("legal", "lee", "seat-lee")
            .offering("sales", "ana", "seat-ana")
            .offering("sales", "ben", "seat-ben")
            .loads("ops", 1, 1)
            .loads("legal", 1, 1)
            .loads("sales", 3, 3)
    };
    // An apply answered at revision 2 and pinned the seats of `ana` and
    // `ben`, who may offer under its rows.
    let pinned_at_two = || {
        let mut machine = marked_run();
        give(&mut machine, seats().written());
        assert_eq!(machine.state().pinned_revision, 2);
        assert_eq!(
            machine.state().offering_seat,
            marks(&[("sales/ana", "seat-ana"), ("sales/ben", "seat-ben")])
        );
        machine
    };
    let bens_offer_to_max = under(
        "to-legal",
        2,
        "sales",
        Usage::Offers,
        "ben",
        "max",
        "seat-ben",
    );
    let bens_offer_to_lee = under(
        "to-lee",
        3,
        "sales",
        Usage::Offers,
        "ben",
        "lee",
        "seat-ben",
    );
    let carried_in_to_lee = under("to-lee", 3, "legal", Usage::CarriedIn, "", "ben", "");

    // The apply-then-launch run: the launch's declaration, taken after the
    // apply, puts `to-lee` in force at revision 3. The launch pins no
    // seat, so that row stood at no pin: the mark of `ben` from the apply
    // admits no offer of his under it, though the launch's declaration
    // stands and the host's own carrying is admitted.
    let mut machine = pinned_at_two();
    asked(
        &mut machine,
        bens_offer_to_max.clone(),
        Effect::UseAdmitted { generation: 2 },
    );
    taken(&mut machine, begin_launch(3));
    for (row, same_content) in three_rows {
        let input = declare(&machine, row, same_content);
        taken(&mut machine, input);
    }
    give(&mut machine, Input::ConcludeLaunch);
    assert_eq!(
        give(&mut machine, Input::LaunchWritten),
        vec![Effect::LaunchStandingSet {
            standing: Standing::Applied
        }]
    );
    asked(
        &mut machine,
        Input::ClassifyTable,
        Effect::TableDeclared { revision: 3 },
    );
    assert_eq!(machine.state().pinned_revision, 2);
    assert_eq!(
        machine.state().offering_seat.get("sales/ben"),
        Some(&"seat-ben".to_string()),
        "the mark the apply left stands"
    );
    asked(
        &mut machine,
        bens_offer_to_lee.clone(),
        Effect::UseNotAdmitted,
    );
    asked(
        &mut machine,
        carried_in_to_lee.clone(),
        Effect::UseAdmitted { generation: 3 },
    );
    // Under the rows that stood at the pin his offer, and `ana`'s, are
    // admitted as before.
    asked(
        &mut machine,
        bens_offer_to_max,
        Effect::UseAdmitted { generation: 2 },
    );
    asked(
        &mut machine,
        use_of("sales", Usage::Offers, "ana", "kim", "seat-ana"),
        Effect::UseAdmitted { generation: 1 },
    );
    // An apply pins at revision 3: the row stood at that pin.
    assert_eq!(judged(&mut machine, 3, &three_rows), Verdict::Unchanged);
    give(&mut machine, seats().pin());
    assert_eq!(machine.state().pinned_revision, 3);
    asked(
        &mut machine,
        bens_offer_to_lee.clone(),
        Effect::UseAdmitted { generation: 3 },
    );

    // The launch-only run answers the same: the row its declaration put in
    // force admits no member's own offer until an apply pins at its
    // revision.
    let mut launched = read_run(2, 0, &[]);
    taken(&mut launched, begin_launch(1));
    let row = declare(&launched, TO_OPS, true);
    taken(&mut launched, row);
    give(&mut launched, Input::ConcludeLaunch);
    give(&mut launched, Input::LaunchWritten);
    asked(
        &mut launched,
        Input::ClassifyTable,
        Effect::TableDeclared { revision: 1 },
    );
    assert_eq!(launched.state().pinned_revision, 0);
    let anas_offer = use_of("sales", Usage::Offers, "ana", "kim", "seat-ana");
    asked(&mut launched, anas_offer.clone(), Effect::UseNotAdmitted);
    asked(
        &mut launched,
        use_of("ops", Usage::CarriedIn, "", "ana", ""),
        Effect::UseAdmitted { generation: 1 },
    );
    pinned(
        &mut launched,
        &[TO_OPS],
        Seats::default()
            .accepting("ops", "kim", "seat-kim")
            .offering("sales", "ana", "seat-ana")
            .loads("ops", 1, 1)
            .loads("sales", 3, 3),
    );
    assert_eq!(launched.state().pinned_revision, 1);
    asked(
        &mut launched,
        anas_offer,
        Effect::UseAdmitted { generation: 1 },
    );

    // A row a write of no known outcome put in force, read back: no use is
    // admitted under a table this run did not declare, and the apply made
    // again pins at its revision.
    let mut machine = pinned_at_two();
    assert_eq!(judged(&mut machine, 3, &three_rows), Verdict::Step);
    give(&mut machine, Input::MarkApply);
    give(&mut machine, Input::ApplyOutcomeNotKnown);
    assert_eq!(
        read(
            &mut machine,
            3,
            &[
                adopt(TO_OPS, 1, None),
                adopt(TO_LEGAL, 1, Some(2)),
                adopt(TO_LEGAL_MAX, 2, None),
                adopt(to_lee, 3, None),
            ],
        ),
        vec![Effect::RecordAdopted { revision: 3 }]
    );
    asked(
        &mut machine,
        bens_offer_to_lee.clone(),
        Effect::UseNotAdmitted,
    );
    asked(
        &mut machine,
        carried_in_to_lee.clone(),
        Effect::UseNotAdmitted,
    );
    assert_eq!(judged(&mut machine, 3, &three_rows), Verdict::Unchanged);
    give(&mut machine, seats().pin());
    asked(
        &mut machine,
        bens_offer_to_lee,
        Effect::UseAdmitted { generation: 3 },
    );
    asked(
        &mut machine,
        carried_in_to_lee,
        Effect::UseAdmitted { generation: 3 },
    );
}

#[test]
fn an_offer_to_a_member_a_lost_write_newly_names_is_not_known_until_the_record_is_read_again() {
    let offer_to = |mob: &str, name: &str| Input::ClassifyOffer {
        mob: mob.to_string(),
        name: name.to_string(),
        member_ref: member(mob, name),
    };
    let applied_at = |seat: &str| Effect::OfferAppliedInThisLoad {
        seat: seat.to_string(),
    };
    // The apply at revision 2 keeps `to-ops` and declares `to-legal` with
    // the acceptor `max`; its write ends with no known outcome.
    let unresolved = || {
        let mut machine = marked_run();
        assert_eq!(
            give(&mut machine, Input::ApplyOutcomeNotKnown),
            vec![Effect::ApplyEnded {
                end: WorkExchangeWriteEnd::OutcomeNotKnown
            }]
        );
        machine
    };

    // The first window: the machine stands unresolved. The owner applies
    // again by itself, so the state passes: the member the lost write newly
    // names is not known. Every other name is answered as it stands, and a
    // member a row in force names is not "not declared".
    let mut machine = unresolved();
    assert_eq!(phase(&machine), Phase::Unresolved);
    assert_eq!(machine.state().naming, set(&["legal/max"]));
    assert!(machine.state().naming_mobs.is_empty());
    asked(
        &mut machine,
        offer_to("legal", "max"),
        Effect::OfferNotKnown,
    );
    asked(
        &mut machine,
        offer_to("legal", "lee"),
        applied_at("seat-lee"),
    );
    asked(&mut machine, offer_to("ops", "kim"), applied_at("seat-kim"));
    asked(
        &mut machine,
        offer_to("legal", "nobody"),
        Effect::OfferNotDeclared,
    );

    // The second window, where the write had not written: the record reads
    // as before, no row in force names `max`, and the apply is made again.
    assert_eq!(
        read(
            &mut machine,
            1,
            &[adopt(TO_OPS, 1, None), adopt(TO_LEGAL, 1, None)],
        ),
        vec![Effect::RecordAdopted { revision: 1 }]
    );
    assert!(machine.state().naming.is_empty());
    asked(
        &mut machine,
        offer_to("legal", "max"),
        Effect::OfferNotDeclared,
    );
    asked(
        &mut machine,
        offer_to("legal", "lee"),
        applied_at("seat-lee"),
    );
    assert_eq!(
        judged(&mut machine, 2, &[(TO_OPS, true), (TO_LEGAL_MAX, true)]),
        Verdict::Step
    );
    asked(
        &mut machine,
        offer_to("legal", "lee"),
        applied_at("seat-lee"),
    );
    give(&mut machine, Input::MarkApply);
    for name in ["lee", "max"] {
        asked(&mut machine, offer_to("legal", name), Effect::OfferNotKnown);
    }

    // The second window, where the write had written: the row that names
    // `max` is in force, so `max` is declared and not applied until the
    // apply made again pins its seat.
    let mut machine = unresolved();
    assert_eq!(
        read(
            &mut machine,
            2,
            &[
                adopt(TO_OPS, 1, None),
                adopt(TO_LEGAL, 1, Some(2)),
                adopt(TO_LEGAL_MAX, 2, None),
            ],
        ),
        vec![Effect::RecordAdopted { revision: 2 }]
    );
    asked(
        &mut machine,
        offer_to("legal", "max"),
        Effect::OfferNotApplied,
    );
    // The table read back at revision 2 is not one this run declared yet:
    // a member whose seat is pinned is not known until the apply made
    // again answers.
    asked(&mut machine, offer_to("ops", "kim"), Effect::OfferNotKnown);
    assert_eq!(
        judged(&mut machine, 2, &[(TO_OPS, true), (TO_LEGAL_MAX, true)]),
        Verdict::Unchanged
    );
    asked(
        &mut machine,
        offer_to("legal", "max"),
        Effect::OfferNotApplied,
    );
    give(
        &mut machine,
        Seats::default()
            .accepting("ops", "kim", "seat-kim")
            .accepting("legal", "max", "seat-max")
            .offering("sales", "ana", "seat-ana")
            .loads("ops", 1, 1)
            .loads("legal", 1, 1)
            .loads("sales", 3, 3)
            .pin(),
    );
    asked(
        &mut machine,
        offer_to("legal", "max"),
        applied_at("seat-max"),
    );
    asked(&mut machine, offer_to("ops", "kim"), applied_at("seat-kim"));
}

#[test]
fn whether_the_launchs_declaration_stands_as_the_applied_one_is_the_machines_answer() {
    let stands = Effect::LaunchDeclarationStands;
    let does_not = Effect::LaunchDeclarationDoesNotStand;
    let question = || Input::ClassifyLaunch;

    // No answer for a run that is not opened; a launch that speaks for no
    // composition applies nothing, so its declaration never stands.
    refused(&mut Authority::new(), question(), Refusal::NotOpen);
    let mut silent = candidate();
    read(&mut silent, 1, &[adopt(TO_OPS, 1, None)]);
    asked(&mut silent, question(), does_not.clone());
    give(&mut silent, begin_launch(1));
    asked(&mut silent, question(), does_not.clone());

    // The launch carried none.
    let mut machine = read_run(2, 0, &[]);
    asked(&mut machine, question(), does_not.clone());

    // The launch applied its declaration: it stands once the write is
    // known to have written, not before.
    taken(&mut machine, begin_launch(1));
    for row in [TO_OPS, TO_LEGAL] {
        let input = declare(&machine, row, true);
        taken(&mut machine, input);
    }
    give(&mut machine, Input::ConcludeLaunch);
    asked(&mut machine, question(), does_not.clone());
    give(&mut machine, Input::LaunchWritten);
    asked(&mut machine, question(), stands.clone());

    // An apply at run time puts another revision in its place: the
    // launch's declaration stands until the table is swapped, and no
    // longer. The run still declared the table, by the apply.
    assert_eq!(
        judged(&mut machine, 2, &[(TO_OPS, true), (TO_LEGAL_MAX, true)]),
        Verdict::Step
    );
    give(&mut machine, Input::MarkApply);
    asked(&mut machine, question(), stands.clone());
    give(&mut machine, four_seats().written());
    asked(&mut machine, question(), does_not.clone());
    asked(
        &mut machine,
        Input::ClassifyTable,
        Effect::TableDeclared { revision: 2 },
    );

    // The launch carried the applied declaration: it stands. A table read
    // later at another revision is not the one it declared, and a record
    // that is no table holds none.
    let mut same = read_run(2, 2, &[adopt(TO_OPS, 1, None)]);
    taken(&mut same, begin_launch(2));
    let row = declare(&same, TO_OPS, true);
    taken(&mut same, row);
    assert_eq!(
        give(&mut same, Input::ConcludeLaunch),
        vec![Effect::LaunchStandingSet {
            standing: Standing::SameAsApplied
        }]
    );
    asked(&mut same, question(), stands.clone());
    read(
        &mut same,
        3,
        &[adopt(TO_OPS, 1, None), adopt(TO_LEGAL, 3, None)],
    );
    asked(&mut same, question(), does_not.clone());
    // A host's record does not go back to an earlier revision: this read
    // only shows what the clause reads (the table's revision against the
    // launch's), not a step a host makes.
    read(&mut same, 2, &[adopt(TO_OPS, 1, None)]);
    asked(&mut same, question(), stands);
    taken(&mut same, Input::BeginRecordRead);
    invalid(&mut same, question(), Invalid::OutOfOrder);
    assert_eq!(
        give(
            &mut same,
            Input::EndRecordRead {
                revision: 0,
                readable: false,
            }
        ),
        vec![Effect::RecordHeldUnreadable]
    );
    asked(&mut same, question(), does_not.clone());

    // Another standing is not "applied": an older declaration.
    let mut older = read_run(2, 3, &[adopt(TO_OPS, 1, None)]);
    assert_eq!(
        give(&mut older, begin_launch(2)),
        vec![Effect::LaunchStandingSet {
            standing: Standing::OlderThanApplied
        }]
    );
    asked(&mut older, question(), does_not);
}

#[test]
fn whether_a_change_may_begin_is_asked_before_the_record_is_read() {
    let change = |another_gateways_row| Input::ClassifyChange {
        another_gateways_row,
    };

    refused(&mut Authority::new(), change(false), Refusal::NotOpen);

    let mut machine = speaking(2);
    asked(&mut machine, change(false), Effect::ChangeMayBegin);
    refused(&mut machine, change(true), Refusal::RouteNotServed);

    let mut keeps_nothing = Authority::new();
    taken(
        &mut keeps_nothing,
        Input::Open {
            speaks: true,
            keeps_document: false,
            withdrawn_limit: 2,
        },
    );
    refused(&mut keeps_nothing, change(true), Refusal::RouteNotServed);
    refused(
        &mut keeps_nothing,
        change(false),
        Refusal::RecordsKeepNothing,
    );

    // While a read, a declaration or a write is under way the question is
    // out of its order.
    taken(&mut machine, Input::BeginRecordRead);
    invalid(&mut machine, change(false), Invalid::OutOfOrder);
    let mut marked = marked_run();
    invalid(&mut marked, change(false), Invalid::OutOfOrder);
}

#[test]
fn a_question_that_meets_a_read_is_a_fault_and_one_to_a_run_not_opened_is_refused() {
    let questions = [
        Input::ClassifyRow {
            row: row_ref("to-ops", 1),
        },
        use_of("ops", Usage::CarriedIn, "", "ana", ""),
        Input::ClassifyOffer {
            mob: "ops".to_string(),
            name: "kim".to_string(),
            member_ref: member("ops", "kim"),
        },
        sever("to-ops", 1),
        Input::ClassifyTable,
        Input::ClassifyLaunch,
    ];

    let mut reading = declared_run();
    taken(&mut reading, Input::BeginRecordRead);
    for question in questions.clone() {
        invalid(&mut reading, question, Invalid::OutOfOrder);
    }

    let mut closed = Authority::new();
    for question in questions {
        refused(&mut closed, question, Refusal::NotOpen);
    }
}

#[test]
fn every_phase_answers_every_input() {
    let closed = Authority::new();
    let silent = candidate();
    let mut refused_launch = candidate();
    give(
        &mut refused_launch,
        Input::BeginDeclaration {
            revision: 1,
            for_launch: true,
            another_gateways_row: true,
        },
    );
    let idle = declared_run();
    let mut reading = declared_run();
    taken(&mut reading, Input::BeginRecordRead);
    let mut declaring = declared_run();
    taken(&mut declaring, begin_apply(2));
    let marked = marked_run();
    let mut unresolved = marked_run();
    give(&mut unresolved, Input::ApplyOutcomeNotKnown);
    let mut settling = read_run(2, 2, &[adopt(TO_OPS, 1, None), adopt(TO_LEGAL, 1, Some(2))]);
    give(
        &mut settling,
        Input::SettleWithdrawn {
            row: row_ref("to-legal", 1),
            sending_graph: Graph::Clear,
            receiving_graph: Graph::Clear,
        },
    );
    let machines = [
        (Phase::Closed, closed),
        (Phase::Candidate, silent),
        (Phase::Refused, refused_launch),
        (Phase::Idle, idle),
        (Phase::Reading, reading),
        (Phase::Declaring, declaring),
        (Phase::Marked, marked),
        (Phase::Unresolved, unresolved),
        (Phase::Settling, settling),
    ];

    for (expected, machine) in machines {
        assert_eq!(phase(&machine), expected);
        let inputs = vec![
            Input::Open {
                speaks: true,
                keeps_document: true,
                withdrawn_limit: 2,
            },
            Input::BeginRecordRead,
            adopt(TO_OPS, 1, None),
            adopt(TO_OPS, 1, Some(2)),
            settled("gone", 1),
            Input::EndRecordRead {
                revision: 2,
                readable: true,
            },
            Input::EndRecordRead {
                revision: 0,
                readable: false,
            },
            begin_apply(2),
            begin_apply(0),
            begin_launch(2),
            Input::BeginDeclaration {
                revision: 2,
                for_launch: true,
                another_gateways_row: true,
            },
            Input::BeginDeclaration {
                revision: 2,
                for_launch: false,
                another_gateways_row: true,
            },
            declare(&machine, TO_OPS, true),
            declare(&machine, TO_LEGAL_MAX, false),
            Input::JudgeDeclaration,
            Input::AbandonDeclaration,
            Input::MarkApply,
            four_seats().pin(),
            Input::ConcludeLaunch,
            four_seats().written(),
            Input::LaunchWritten,
            Input::ApplyNotWritten,
            Input::ApplyOutcomeNotKnown,
            Input::SettleWithdrawn {
                row: row_ref("to-legal", 1),
                sending_graph: Graph::Clear,
                receiving_graph: Graph::HoldsOpen,
            },
            Input::SettleWithdrawn {
                row: row_ref("to-legal", 1),
                sending_graph: Graph::Clear,
                receiving_graph: Graph::Clear,
            },
            Input::SettleWritten,
            Input::SettleNotSettled {
                end: WorkExchangeWriteEnd::NotWritten,
            },
            Input::MobLoadBegan {
                mob: "ops".to_string(),
            },
            Input::MobLoaded {
                mob: "ops".to_string(),
            },
            Input::ClassifyRow {
                row: row_ref("to-ops", 1),
            },
            use_of("sales", Usage::Offers, "ana", "kim", "seat-ana"),
            Input::ClassifyOffer {
                mob: "ops".to_string(),
                name: "kim".to_string(),
                member_ref: member("ops", "kim"),
            },
            sever("to-legal", 1),
            Input::ClassifyChange {
                another_gateways_row: false,
            },
            Input::ClassifyChange {
                another_gateways_row: true,
            },
            Input::ClassifyTable,
            Input::ClassifyLaunch,
        ];
        for input in inputs {
            let mut fork = machine.fork();
            let answered = WorkExchangeLifecycleMachineMutator::apply(&mut fork, input.clone());
            let transition = match answered {
                Ok(transition) => transition,
                Err(error) => panic!("{expected:?} has no arm for {input:?}: {error:?}"),
            };
            assert!(
                transition.effects().len() <= 1,
                "{expected:?} answers {input:?} once: {:?}",
                transition.effects()
            );
            // An input that is refused, or is no input of the lifecycle,
            // changes nothing.
            if matches!(
                transition.effects(),
                [Effect::InputRefused { .. } | Effect::InputInvalid { .. }]
            ) {
                assert_eq!(
                    fork.state(),
                    machine.state(),
                    "{expected:?} refuses {input:?} and stays as it is"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------
// One settled entry for a pair id
// ---------------------------------------------------------------------

#[test]
fn the_sever_is_asked_at_or_below_the_highest_settled_generation_of_its_pair() {
    // `to-legal` was settled up to generation 3; its generation 4 is
    // withdrawn in the table and its generation 6 is in force.
    let mut machine = read_run(
        2,
        6,
        &[
            adopt(TO_LEGAL, 4, Some(5)),
            adopt(TO_LEGAL, 6, None),
            settled("to-legal", 3),
        ],
    );
    assert_eq!(machine.state().settled_generation.get("to-legal"), Some(&3));

    // At the entry and below it: the host may ask, though the record keeps
    // no entry of the lower generations.
    for covered in [1, 2, 3] {
        asked(
            &mut machine,
            sever("to-legal", covered),
            Effect::SeverMayBeAsked,
        );
    }
    // A withdrawn row of the table, above the entry: by the table.
    asked(&mut machine, sever("to-legal", 4), Effect::SeverMayBeAsked);
    // Above the entry and not in the table; a row in force; no generation;
    // a pair with no entry.
    for not_covered in [5, 6, 0] {
        asked(
            &mut machine,
            sever("to-legal", not_covered),
            Effect::SeverMustNotBeAsked,
        );
    }
    asked(
        &mut machine,
        sever("to-ops", 1),
        Effect::SeverMustNotBeAsked,
    );

    // A row in force is never asked for, whatever its pair's entry says.
    let mut in_force = read_run(2, 2, &[adopt(TO_OPS, 1, None), settled("to-ops", 2)]);
    asked(
        &mut in_force,
        sever("to-ops", 1),
        Effect::SeverMustNotBeAsked,
    );
    asked(&mut in_force, sever("to-ops", 2), Effect::SeverMayBeAsked);
}

#[test]
fn a_pair_keeps_one_settled_entry_which_a_settle_raises_and_never_lowers() {
    let settle = |generation| Input::SettleWithdrawn {
        row: row_ref("to-legal", generation),
        sending_graph: Graph::Clear,
        receiving_graph: Graph::Clear,
    };

    // `to-legal` was settled up to generation 3, and its generations 1 and
    // 4 are withdrawn in the table.
    let mut machine = read_run(
        2,
        6,
        &[
            adopt(TO_LEGAL, 1, Some(2)),
            adopt(TO_LEGAL, 4, Some(5)),
            settled("to-legal", 3),
        ],
    );
    asked(
        &mut machine,
        sever("to-legal", 5),
        Effect::SeverMustNotBeAsked,
    );

    // The settle of a higher generation raises the pair's entry: one
    // entry for the pair, now at 4, and the row is gone from the table.
    give(&mut machine, settle(4));
    assert_eq!(
        give(&mut machine, Input::SettleWritten),
        vec![Effect::RowSettled]
    );
    let state = machine.state();
    assert_eq!(state.settled_generation.get("to-legal"), Some(&4));
    assert_eq!(state.settled_generation.len(), 1);
    assert!(!state.row_pair.contains_key("to-legal@4"));
    asked(&mut machine, sever("to-legal", 4), Effect::SeverMayBeAsked);
    asked(
        &mut machine,
        sever("to-legal", 5),
        Effect::SeverMustNotBeAsked,
    );

    // The settle of a lower generation leaves the entry where it is.
    give(&mut machine, settle(1));
    assert_eq!(
        give(&mut machine, Input::SettleWritten),
        vec![Effect::RowSettled]
    );
    let state = machine.state();
    assert_eq!(state.settled_generation.get("to-legal"), Some(&4));
    assert_eq!(state.settled_generation.len(), 1);
    assert!(state.withdrawn_set.is_empty());

    // The first settle of a pair makes its entry.
    let mut first = read_run(2, 2, &[adopt(TO_LEGAL, 1, Some(2))]);
    assert!(first.state().settled_generation.is_empty());
    give(&mut first, settle(1));
    give(&mut first, Input::SettleWritten);
    assert_eq!(first.state().settled_generation.get("to-legal"), Some(&1));
}
