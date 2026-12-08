//! Focused behavioural tests for the canonical
//! `WorkDeclaredRowsLifecycleMachine`.
//!
//! The machine is realm-scoped: every test drives the ONE state of a host
//! realm's record of declared register rows. It reads no record and no mob:
//! the shell hands in what it read as raw facts (the rows of the record,
//! what it read of a declared member's seat, which incarnation of a mob
//! ended and which stands now, how a write ended), and the machine decides.
//! Rows, slots, mobs, incarnations and authorities are references here as
//! they are for the machine: texts it compares and never reads.
//!
//! [`every_phase_answers_every_input`] gives every input to a machine in
//! each of the seven phases.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::collections::BTreeSet;

use meerkat_machine_schema::catalog::dsl::work_declared_rows_lifecycle::{
    WorkDeclaredEarlierSeat, WorkDeclaredMobEnded, WorkDeclaredMobNow, WorkDeclaredRowKind,
    WorkDeclaredRowsLifecycleEffect, WorkDeclaredRowsLifecycleInput,
    WorkDeclaredRowsLifecycleInvalid, WorkDeclaredRowsLifecycleMachineAuthority,
    WorkDeclaredRowsLifecycleMachineMutator, WorkDeclaredRowsLifecyclePhase,
    WorkDeclaredRowsLifecycleRefusal, WorkDeclaredSeatNow, WorkDeclaredSpeaking,
};

type Authority = WorkDeclaredRowsLifecycleMachineAuthority;
type Input = WorkDeclaredRowsLifecycleInput;
type Effect = WorkDeclaredRowsLifecycleEffect;
type Phase = WorkDeclaredRowsLifecyclePhase;
type Refusal = WorkDeclaredRowsLifecycleRefusal;
type Invalid = WorkDeclaredRowsLifecycleInvalid;
type Kind = WorkDeclaredRowKind;
type SeatNow = WorkDeclaredSeatNow;
type Ended = WorkDeclaredMobEnded;
type MobNow = WorkDeclaredMobNow;
type Speaking = WorkDeclaredSpeaking;
type EarlierSeat = WorkDeclaredEarlierSeat;

// ---------------------------------------------------------------------
// The machine, one input at a time
// ---------------------------------------------------------------------

fn give(machine: &mut Authority, input: Input) -> Vec<Effect> {
    WorkDeclaredRowsLifecycleMachineMutator::apply(machine, input)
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

/// `input` is answered `answer` and changes nothing.
fn answered_unchanged(machine: &mut Authority, input: Input, answer: Effect) {
    let before = machine.state().clone();
    let answered = give(machine, input.clone());
    assert_eq!(answered, vec![answer], "{input:?}");
    assert_eq!(machine.state(), &before, "{input:?} changes nothing");
}

fn phase(machine: &Authority) -> Phase {
    machine.state().lifecycle_phase
}

// ---------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------

/// A declaration: what the row is, for which mob, pinned to a seat of
/// which incarnation of it, with which authority.
#[derive(Debug, Clone, Copy)]
struct Row {
    slot: &'static str,
    kind: Kind,
    mob: &'static str,
    incarnation: &'static str,
    authority: &'static str,
}

/// `ops` lets its member `kim`, in its first seat, decide about pricing.
const PRICING: Row = Row {
    slot: "ops/grant/pricing",
    kind: Kind::Grant,
    mob: "ops",
    incarnation: "ops-1",
    authority: "kim@ops-1/1 decides pricing",
};

/// The same grant name, for `kim` in the seat it was placed in again.
const PRICING_SECOND_SEAT: Row = Row {
    slot: "ops/grant/pricing",
    kind: Kind::Grant,
    mob: "ops",
    incarnation: "ops-1",
    authority: "kim@ops-1/2 decides pricing",
};

/// `ops` lets its member `lee` decide about staffing.
const STAFFING: Row = Row {
    slot: "ops/grant/staffing",
    kind: Kind::Grant,
    mob: "ops",
    incarnation: "ops-1",
    authority: "lee@ops-1/1 decides staffing",
};

/// `lee` of `ops` succeeds `kim` on the responsibility for one work item.
const HANDOVER: Row = Row {
    slot: "ops/succession/w1/kim/lee",
    kind: Kind::Succession,
    mob: "ops",
    incarnation: "ops-1",
    authority: "lee@ops-1/1 succeeds kim on w1",
};

/// A grant of a later incarnation of `ops`.
const PRICING_LATER_MOB: Row = Row {
    slot: "ops/grant/pricing-later",
    kind: Kind::Grant,
    mob: "ops",
    incarnation: "ops-2",
    authority: "kim@ops-2/1 decides pricing",
};

/// A grant of another mob.
const SALES_QUOTES: Row = Row {
    slot: "sales/grant/quotes",
    kind: Kind::Grant,
    mob: "sales",
    incarnation: "sales-1",
    authority: "ana@sales-1/1 decides quotes",
};

/// The row's reference: one text for a slot at a generation.
fn row_ref(slot: &str, generation: u64) -> String {
    format!("{slot}@{generation}")
}

fn set(names: &[String]) -> BTreeSet<String> {
    names.iter().cloned().collect()
}

/// One row of the record, at `generation`.
fn adopt(row: Row, generation: u64) -> Input {
    Input::AdoptRow {
        row: row_ref(row.slot, generation),
        slot: row.slot.to_string(),
        kind: row.kind,
        mob: row.mob.to_string(),
        incarnation: row.incarnation.to_string(),
        authority: row.authority.to_string(),
        generation,
        used: false,
    }
}

/// One row of the record a take-over used, at `generation`.
fn adopt_used(row: Row, generation: u64) -> Input {
    Input::AdoptRow {
        row: row_ref(row.slot, generation),
        slot: row.slot.to_string(),
        kind: row.kind,
        mob: row.mob.to_string(),
        incarnation: row.incarnation.to_string(),
        authority: row.authority.to_string(),
        generation,
        used: true,
    }
}

/// A take-over uses the row of `row`'s slot at `generation`.
fn use_row(row: Row, generation: u64) -> Input {
    Input::UseRow {
        row: row_ref(row.slot, generation),
        slot: row.slot.to_string(),
    }
}

/// A declaration of `row` over the record `machine` holds, as the shell
/// hands it in: under the reference of the slot at the next revision.
fn declare_with(machine: &Authority, row: Row, seat_now: SeatNow, slot_seat_ended: bool) -> Input {
    Input::Declare {
        row: row_ref(row.slot, machine.state().revision + 1),
        slot: row.slot.to_string(),
        kind: row.kind,
        mob: row.mob.to_string(),
        incarnation: row.incarnation.to_string(),
        authority: row.authority.to_string(),
        seat_now,
        slot_seat_ended,
        rests_on_seat_end: false,
        earlier_seat: EarlierSeat::NotKnown,
    }
}

/// A declaration of a succession that rests on the earlier seat's end,
/// with what was read of that seat.
fn declare_resting(
    machine: &Authority,
    row: Row,
    seat_now: SeatNow,
    earlier_seat: EarlierSeat,
) -> Input {
    Input::Declare {
        row: row_ref(row.slot, machine.state().revision + 1),
        slot: row.slot.to_string(),
        kind: row.kind,
        mob: row.mob.to_string(),
        incarnation: row.incarnation.to_string(),
        authority: row.authority.to_string(),
        seat_now,
        slot_seat_ended: false,
        rests_on_seat_end: true,
        earlier_seat,
    }
}

/// A declaration for a member the mob seats now.
fn declare(machine: &Authority, row: Row) -> Input {
    declare_with(machine, row, SeatNow::Seated, false)
}

fn withdraw(row: Row) -> Input {
    Input::Withdraw {
        slot: row.slot.to_string(),
    }
}

/// A mob ended: `ended` is the incarnation that ended where it is known,
/// `standing` what was read of the mob under the id now.
fn release(mob: &str, ended: Option<&str>, mob_now: MobNow, standing: &str) -> Input {
    Input::ReleaseWithMob {
        mob: mob.to_string(),
        ended: if ended.is_some() {
            Ended::Known
        } else {
            Ended::NotKnown
        },
        ended_incarnation: ended.unwrap_or_default().to_string(),
        mob_now,
        standing_incarnation: standing.to_string(),
    }
}

// ---------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------

fn opened(keeps_document: bool, row_limit: u64) -> Authority {
    let mut machine = Authority::new();
    taken(
        &mut machine,
        Input::Open {
            keeps_document,
            row_limit,
        },
    );
    machine
}

/// A run whose records keep the document, with this limit. Its reads say
/// that the launch speaks ([`read`]).
fn speaking(row_limit: u64) -> Authority {
    opened(true, row_limit)
}

/// A run of a launch that speaks for no composition: its reads say so
/// ([`read_as`] with [`Speaking::DoesNotSpeak`]).
fn candidate() -> Authority {
    opened(true, 8)
}

/// The end of a read.
fn end_of_read(revision: u64, readable: bool, speaking: Speaking) -> Input {
    Input::EndRecordRead {
        revision,
        readable,
        speaking,
    }
}

/// Hand in a record of `rows` at `revision` and end the read as readable,
/// with what the read states of the launch.
fn read_as(
    machine: &mut Authority,
    revision: u64,
    rows: &[Input],
    speaking: Speaking,
) -> Vec<Effect> {
    taken(machine, Input::BeginRecordRead);
    for row in rows {
        taken(machine, row.clone());
    }
    give(machine, end_of_read(revision, true, speaking))
}

/// Hand in a record of `rows` at `revision` and end the read as readable,
/// in a launch that speaks.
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
            speaking: Speaking::Speaks,
        },
    )
}

/// A run that speaks and read a record of `rows` at `revision`.
fn read_run(revision: u64, rows: &[Input]) -> Authority {
    let mut machine = speaking(8);
    read(&mut machine, revision, rows);
    assert_eq!(phase(&machine), Phase::Read);
    machine
}

/// A run that read a record of the pricing grant, the staffing grant and
/// the handover, at revision 3.
fn three_rows() -> Authority {
    read_run(
        3,
        &[adopt(PRICING, 1), adopt(STAFFING, 2), adopt(HANDOVER, 3)],
    )
}

fn image_of(machine: &Authority) -> BTreeSet<String> {
    machine.state().image.clone()
}

// ---------------------------------------------------------------------
// The open and the read
// ---------------------------------------------------------------------

#[test]
fn the_run_is_opened_once() {
    let mut machine = Authority::new();
    assert_eq!(phase(&machine), Phase::Closed);
    taken(
        &mut machine,
        Input::Open {
            keeps_document: false,
            row_limit: 5,
        },
    );
    assert_eq!(phase(&machine), Phase::NotRead);
    let state = machine.state();
    assert_eq!(state.speaking, Speaking::NotRead);
    assert!(!state.keeps_document);
    assert_eq!(state.row_limit, 5);
    assert!(!state.image_known);

    let again = Input::Open {
        keeps_document: true,
        row_limit: 1,
    };
    invalid(&mut machine, again.clone(), Invalid::AlreadyOpened);
    let mut read = three_rows();
    invalid(&mut read, again.clone(), Invalid::AlreadyOpened);
    let pricing = withdraw(PRICING);
    give(&mut read, pricing);
    assert_eq!(phase(&read), Phase::Writing);
    invalid(&mut read, again, Invalid::AlreadyOpened);
}

#[test]
fn a_read_exchanges_every_row_for_the_record() {
    let mut machine = speaking(8);
    let all = BTreeSet::from([
        row_ref(PRICING.slot, 1),
        row_ref(STAFFING.slot, 2),
        row_ref(HANDOVER.slot, 3),
    ]);
    assert_eq!(
        read(
            &mut machine,
            3,
            &[adopt(PRICING, 1), adopt(STAFFING, 2), adopt(HANDOVER, 3)],
        ),
        vec![Effect::RecordAdopted {
            revision: 3,
            image: all.clone(),
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Read);
    assert_eq!(state.revision, 3);
    assert_eq!(state.declared_set, all);
    assert!(state.image_known);
    assert_eq!(state.image, all);
    assert_eq!(
        state.grant_rows,
        BTreeSet::from([row_ref(PRICING.slot, 1), row_ref(STAFFING.slot, 2)])
    );
    assert_eq!(
        state.succession_rows,
        BTreeSet::from([row_ref(HANDOVER.slot, 3)])
    );
    assert_eq!(
        state.slot_row.get(PRICING.slot),
        Some(&row_ref(PRICING.slot, 1))
    );
    assert_eq!(
        state.row_incarnation.get(&row_ref(PRICING.slot, 1)),
        Some(&"ops-1".to_string())
    );

    // The next read holds what the record holds then, and nothing of the
    // read before it. No image is stated while the rows are handed in.
    taken(&mut machine, Input::BeginRecordRead);
    assert_eq!(phase(&machine), Phase::Reading);
    assert!(!machine.state().image_known);
    assert!(machine.state().image.is_empty());
    assert!(machine.state().row_slot.is_empty());
    taken(&mut machine, adopt(STAFFING, 2));
    assert_eq!(
        give(
            &mut machine,
            Input::EndRecordRead {
                revision: 4,
                readable: true,
                speaking: Speaking::Speaks,
            }
        ),
        vec![Effect::RecordAdopted {
            revision: 4,
            image: BTreeSet::from([row_ref(STAFFING.slot, 2)]),
        }]
    );
    assert_eq!(
        machine.state().declared_set,
        BTreeSet::from([row_ref(STAFFING.slot, 2)])
    );
    assert!(machine.state().succession_rows.is_empty());

    // A read that finds no row, at a higher revision, leaves none: the
    // exchange goes down to nothing.
    assert_eq!(
        read(&mut machine, 5, &[]),
        vec![Effect::RecordAdopted {
            revision: 5,
            image: BTreeSet::new(),
        }]
    );
    assert_eq!(phase(&machine), Phase::Read);
    assert_eq!(machine.state().revision, 5);
    assert!(machine.state().declared_set.is_empty());
    assert!(machine.state().row_slot.is_empty());
    assert!(machine.state().slot_row.is_empty());
    assert!(machine.state().grant_rows.is_empty());
    assert!(machine.state().image_known);
    assert!(machine.state().image.is_empty());

    // A record with no document is a record of no row, at revision 0.
    let mut empty = speaking(8);
    assert_eq!(
        read(&mut empty, 0, &[]),
        vec![Effect::RecordAdopted {
            revision: 0,
            image: BTreeSet::new(),
        }]
    );
    assert!(empty.state().image_known);
    assert_eq!(phase(&empty), Phase::Read);
}

#[test]
fn a_record_does_not_go_back_inside_one_run() {
    let rows = [adopt(PRICING, 1), adopt(STAFFING, 2), adopt(HANDOVER, 3)];
    let all = BTreeSet::from([
        row_ref(PRICING.slot, 1),
        row_ref(STAFFING.slot, 2),
        row_ref(HANDOVER.slot, 3),
    ]);
    let adopted = vec![Effect::RecordAdopted {
        revision: 3,
        image: all,
    }];

    // The mark is the highest revision the run read as a record, whatever
    // the read stated of the launch: with an image or without one.
    for stated in [Speaking::Speaks, Speaking::DoesNotSpeak, Speaking::NotRead] {
        let mut machine = speaking(8);
        assert_eq!(machine.state().highest_revision, 0);
        read_as(&mut machine, 3, &rows, stated);
        assert_eq!(phase(&machine), Phase::Read);
        assert_eq!(machine.state().highest_revision, 3);

        // A document of a lower revision is no record of this run. The
        // mark is kept across the begin of the read and by its end.
        taken(&mut machine, Input::BeginRecordRead);
        assert_eq!(machine.state().highest_revision, 3);
        taken(&mut machine, adopt(PRICING, 1));
        assert_eq!(
            give(&mut machine, end_of_read(2, true, Speaking::Speaks)),
            vec![Effect::RecordHeldNotReadable]
        );
        assert_eq!(phase(&machine), Phase::NotReadable);
        assert!(machine.state().row_slot.is_empty(), "no row is known");
        assert!(!machine.state().image_known, "no image is stated");
        assert_eq!(machine.state().revision, 0);
        assert_eq!(machine.state().highest_revision, 3);

        // Nor is no document, where a record stood above revision 0.
        assert_eq!(
            read(&mut machine, 0, &[]),
            vec![Effect::RecordHeldNotReadable]
        );
        assert_eq!(machine.state().highest_revision, 3);

        // A read at the mark is a record again.
        assert_eq!(read(&mut machine, 3, &rows), adopted);
        assert_eq!(phase(&machine), Phase::Read);
    }

    // A write raises the mark only where it is known to have written: not
    // where it is staged, not where it is known not to have written and
    // not where its outcome is not known.
    let mut machine = three_rows();
    give(&mut machine, withdraw(PRICING));
    assert_eq!(phase(&machine), Phase::Writing);
    assert_eq!(machine.state().highest_revision, 3);
    let mut not_written = machine.fork();
    give(&mut not_written, Input::WriteNotWritten);
    assert_eq!(not_written.state().highest_revision, 3);
    let mut not_known = machine.fork();
    give(&mut not_known, Input::WriteOutcomeNotKnown);
    assert_eq!(not_known.state().highest_revision, 3);
    give(&mut machine, Input::WriteWritten);
    assert_eq!(machine.state().revision, 4);
    assert_eq!(machine.state().highest_revision, 4);

    // After the write that landed, the record it replaced is no record.
    assert_eq!(
        read(&mut machine, 3, &rows),
        vec![Effect::RecordHeldNotReadable]
    );
    // After the write of no known outcome, a read that finds the record
    // where it stood is a record: the write had not landed.
    assert_eq!(read(&mut not_known, 3, &rows), adopted);
}

#[test]
fn a_read_that_failed_or_is_no_record_states_no_image() {
    let end = |revision, readable| end_of_read(revision, readable, Speaking::Speaks);
    let not_readable = |machine: &Authority| {
        let state = machine.state();
        assert_eq!(phase(machine), Phase::NotReadable);
        assert!(!state.image_known, "no image is stated");
        assert!(state.image.is_empty());
        assert!(state.row_slot.is_empty(), "no row is known");
        assert!(state.slot_row.is_empty());
        assert!(state.declared_set.is_empty());
        assert!(state.grant_rows.is_empty());
        assert_eq!(state.revision, 0);
    };

    // A read that failed, over a record that was read before: the rows
    // and the image that stood are gone.
    let mut machine = three_rows();
    taken(&mut machine, Input::BeginRecordRead);
    assert_eq!(
        give(&mut machine, end(0, false)),
        vec![Effect::RecordHeldNotReadable]
    );
    not_readable(&machine);

    // Nothing is changed over it.
    let pricing = declare(&machine, PRICING);
    refused(&mut machine, pricing, Refusal::RecordNotReadable);
    refused(&mut machine, withdraw(PRICING), Refusal::RecordNotReadable);
    refused(
        &mut machine,
        release("ops", Some("ops-1"), MobNow::NoMob, ""),
        Refusal::RecordNotReadable,
    );

    // The next read that ends as a record states its image again.
    assert_eq!(
        read(&mut machine, 3, &[adopt(PRICING, 1)]),
        vec![Effect::RecordAdopted {
            revision: 3,
            image: BTreeSet::from([row_ref(PRICING.slot, 1)]),
        }]
    );

    // No record: a reference that stands twice.
    let mut twice = speaking(8);
    taken(&mut twice, Input::BeginRecordRead);
    taken(&mut twice, adopt(PRICING, 1));
    taken(&mut twice, adopt(PRICING, 1));
    assert!(twice.state().read_malformed);
    assert_eq!(
        give(&mut twice, end(1, true)),
        vec![Effect::RecordHeldNotReadable]
    );
    not_readable(&twice);
    assert!(!twice.state().read_malformed);

    // No record: two rows for one slot.
    let mut one_slot = speaking(8);
    taken(&mut one_slot, Input::BeginRecordRead);
    taken(&mut one_slot, adopt(PRICING, 1));
    taken(&mut one_slot, adopt(PRICING_SECOND_SEAT, 2));
    assert_eq!(
        give(&mut one_slot, end(2, true)),
        vec![Effect::RecordHeldNotReadable]
    );
    not_readable(&one_slot);

    // No record: a row with no generation.
    let mut no_generation = speaking(8);
    taken(&mut no_generation, Input::BeginRecordRead);
    taken(&mut no_generation, adopt(PRICING, 0));
    assert_eq!(
        give(&mut no_generation, end(1, true)),
        vec![Effect::RecordHeldNotReadable]
    );
    not_readable(&no_generation);

    // No record: a generation later than the revision.
    let mut ahead = speaking(8);
    taken(&mut ahead, Input::BeginRecordRead);
    taken(&mut ahead, adopt(PRICING, 2));
    assert_eq!(
        give(&mut ahead, end(1, true)),
        vec![Effect::RecordHeldNotReadable]
    );
    not_readable(&ahead);
}

#[test]
fn a_launch_that_speaks_for_no_composition_reads_and_changes_nothing() {
    let mut machine = candidate();
    assert_eq!(
        read_as(
            &mut machine,
            2,
            &[adopt(PRICING, 1), adopt(HANDOVER, 2)],
            Speaking::DoesNotSpeak
        ),
        vec![Effect::RecordAdopted {
            revision: 2,
            image: BTreeSet::new(),
        }]
    );
    // It holds the rows it read, and puts none of them in an image.
    assert_eq!(phase(&machine), Phase::Read);
    assert_eq!(machine.state().declared_set.len(), 2);
    assert!(machine.state().image_known);
    assert!(machine.state().image.is_empty());

    let staffing = declare(&machine, STAFFING);
    refused(&mut machine, staffing, Refusal::CandidateLaunch);
    let not_seated = declare_with(&machine, STAFFING, SeatNow::NotSeated, false);
    refused(&mut machine, not_seated, Refusal::CandidateLaunch);
    refused(&mut machine, withdraw(PRICING), Refusal::CandidateLaunch);
    refused(&mut machine, withdraw(STAFFING), Refusal::CandidateLaunch);
    refused(
        &mut machine,
        release("ops", Some("ops-1"), MobNow::NoMob, ""),
        Refusal::CandidateLaunch,
    );
    refused(
        &mut machine,
        release("ops", None, MobNow::NotKnown, ""),
        Refusal::CandidateLaunch,
    );

    refused(&mut machine, use_row(HANDOVER, 2), Refusal::CandidateLaunch);

    // It reads again as often as it is asked, with the same end.
    assert_eq!(
        read_as(
            &mut machine,
            2,
            &[adopt(PRICING, 1)],
            Speaking::DoesNotSpeak
        ),
        vec![Effect::RecordAdopted {
            revision: 2,
            image: BTreeSet::new(),
        }]
    );
}

// ---------------------------------------------------------------------
// A declaration
// ---------------------------------------------------------------------

#[test]
fn a_declaration_is_refused_in_the_order_of_its_checks() {
    // Records that keep nothing refuse before the seat is looked at.
    let mut keeps_nothing = opened(false, 8);
    read(&mut keeps_nothing, 0, &[]);
    let not_seated = declare_with(&keeps_nothing, PRICING, SeatNow::NotSeated, false);
    refused(&mut keeps_nothing, not_seated, Refusal::RecordsKeepNothing);
    let seated = declare(&keeps_nothing, PRICING);
    refused(&mut keeps_nothing, seated, Refusal::RecordsKeepNothing);
    refused(
        &mut keeps_nothing,
        withdraw(PRICING),
        Refusal::RecordsKeepNothing,
    );

    // The seat is looked at before the slot: over a slot that holds the
    // same authority, over one that holds another, and at the limit.
    let mut machine = read_run(1, &[adopt(PRICING, 1)]);
    for (row, slot_seat_ended) in [
        (PRICING, false),
        (PRICING_SECOND_SEAT, false),
        (PRICING_SECOND_SEAT, true),
        (STAFFING, false),
    ] {
        let not_seated = declare_with(&machine, row, SeatNow::NotSeated, slot_seat_ended);
        refused(&mut machine, not_seated, Refusal::MemberNotSeated);
        let not_known = declare_with(&machine, row, SeatNow::NotKnown, slot_seat_ended);
        refused(&mut machine, not_known, Refusal::SeatNotKnown);
    }
    let mut full = opened(true, 1);
    read(&mut full, 1, &[adopt(PRICING, 1)]);
    let not_seated = declare_with(&full, STAFFING, SeatNow::NotSeated, false);
    refused(&mut full, not_seated, Refusal::MemberNotSeated);
}

#[test]
fn a_declared_row_enters_the_record_and_the_image_when_its_write_is_written() {
    let mut machine = speaking(8);
    read(&mut machine, 0, &[]);
    let pricing = row_ref(PRICING.slot, 1);

    // The write is asked for at the next revision. The row is in no image
    // while it is under way.
    let input = declare(&machine, PRICING);
    assert_eq!(
        give(&mut machine, input),
        vec![Effect::RecordWriteRequested {
            revision: 1,
            image: BTreeSet::new(),
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Writing);
    assert_eq!(state.staged_revision, 1);
    assert_eq!(state.open_declared, BTreeSet::from([pricing.clone()]));
    assert!(state.open_withdrawn.is_empty());
    assert!(state.declared_set.is_empty(), "in no record yet");
    assert!(state.image.is_empty());
    assert_eq!(state.revision, 0);
    assert_eq!(state.row_generation.get(&pricing), Some(&1));

    // Known to have written: the row is a row of the record at the next
    // revision, which is its generation, and it is in the image.
    assert_eq!(
        give(&mut machine, Input::WriteWritten),
        vec![Effect::WriteLanded {
            revision: 1,
            image: BTreeSet::from([pricing.clone()]),
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Read);
    assert_eq!(state.revision, 1);
    assert_eq!(state.staged_revision, 0);
    assert!(state.open_declared.is_empty());
    assert_eq!(state.declared_set, BTreeSet::from([pricing.clone()]));
    assert_eq!(state.grant_rows, BTreeSet::from([pricing.clone()]));
    assert_eq!(state.slot_row.get(PRICING.slot), Some(&pricing));

    // A succession is a row of its own kind, with the revision after.
    let handover = row_ref(HANDOVER.slot, 2);
    let input = declare(&machine, HANDOVER);
    assert_eq!(
        give(&mut machine, input),
        vec![Effect::RecordWriteRequested {
            revision: 2,
            image: BTreeSet::from([pricing.clone()]),
        }]
    );
    assert_eq!(
        give(&mut machine, Input::WriteWritten),
        vec![Effect::WriteLanded {
            revision: 2,
            image: BTreeSet::from([pricing.clone(), handover.clone()]),
        }]
    );
    let state = machine.state();
    assert_eq!(state.succession_rows, BTreeSet::from([handover.clone()]));
    assert_eq!(state.grant_rows, BTreeSet::from([pricing]));
    assert_eq!(state.row_generation.get(&handover), Some(&2));
}

#[test]
fn the_same_authority_declared_again_is_unchanged_and_another_is_refused_while_its_seat_stands() {
    let mut machine = three_rows();

    // The same authority: nothing is written, and the generation the row
    // has is answered, whatever is said of the slot's seat.
    let again = declare(&machine, PRICING);
    answered_unchanged(&mut machine, again, Effect::RowStands { generation: 1 });
    let again = declare_with(&machine, PRICING, SeatNow::Seated, true);
    answered_unchanged(&mut machine, again, Effect::RowStands { generation: 1 });
    let again = declare(&machine, HANDOVER);
    answered_unchanged(&mut machine, again, Effect::RowStands { generation: 3 });

    // Another authority under the name, while the seat of the row that
    // stands there stands or cannot be told about: refused.
    let other = declare(&machine, PRICING_SECOND_SEAT);
    refused(&mut machine, other, Refusal::NameInUse);
    assert_eq!(phase(&machine), Phase::Read);
}

#[test]
fn a_row_whose_seat_ended_is_replaced_under_its_slot() {
    let old = row_ref(PRICING.slot, 1);
    let new = row_ref(PRICING.slot, 4);
    let staffing = row_ref(STAFFING.slot, 2);
    let handover = row_ref(HANDOVER.slot, 3);
    let others = BTreeSet::from([staffing.clone(), handover.clone()]);

    // The write makes the declared row and takes the old one out, which
    // leaves the image at once.
    let mut machine = three_rows();
    let input = declare_with(&machine, PRICING_SECOND_SEAT, SeatNow::Seated, true);
    assert_eq!(
        give(&mut machine, input.clone()),
        vec![Effect::RecordWriteRequested {
            revision: 4,
            image: others.clone(),
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Writing);
    assert_eq!(state.open_declared, BTreeSet::from([new.clone()]));
    assert_eq!(state.open_withdrawn, BTreeSet::from([old.clone()]));
    assert!(state.declared_set.contains(&old), "the record holds it yet");
    assert_eq!(state.slot_row.get(PRICING.slot), Some(&old));

    // Known not to have written: the old row stands and is in the image
    // again; the declared row is dropped.
    let mut not_written = machine.fork();
    assert_eq!(
        give(&mut not_written, Input::WriteNotWritten),
        vec![Effect::WriteDidNotLand {
            image: BTreeSet::from([old.clone(), staffing.clone(), handover.clone()]),
        }]
    );
    let state = not_written.state();
    assert_eq!(phase(&not_written), Phase::Read);
    assert_eq!(state.revision, 3);
    assert_eq!(state.staged_revision, 0);
    assert!(state.open_declared.is_empty() && state.open_withdrawn.is_empty());
    assert!(!state.row_slot.contains_key(&new));
    assert_eq!(state.slot_row.get(PRICING.slot), Some(&old));
    // The same declaration is taken again, under the same reference.
    assert_eq!(
        give(&mut not_written, input),
        vec![Effect::RecordWriteRequested {
            revision: 4,
            image: others,
        }]
    );

    // Known to have written: the old row is gone, and the declared row is
    // the slot's row with the new revision as its generation.
    assert_eq!(
        give(&mut machine, Input::WriteWritten),
        vec![Effect::WriteLanded {
            revision: 4,
            image: BTreeSet::from([new.clone(), staffing, handover]),
        }]
    );
    let state = machine.state();
    assert_eq!(state.revision, 4);
    assert!(!state.row_slot.contains_key(&old));
    assert!(!state.declared_set.contains(&old));
    assert!(!state.grant_rows.contains(&old));
    assert_eq!(state.slot_row.get(PRICING.slot), Some(&new));
    assert_eq!(state.row_generation.get(&new), Some(&4));
    assert_eq!(
        state.row_authority.get(&new),
        Some(&PRICING_SECOND_SEAT.authority.to_string())
    );
    assert_eq!(state.grant_rows.len(), 2);
}

#[test]
fn a_reference_that_names_a_row_is_no_reference_of_a_new_row() {
    let mut machine = three_rows();

    // Into an empty slot.
    let known = Input::Declare {
        row: row_ref(PRICING.slot, 1),
        slot: SALES_QUOTES.slot.to_string(),
        kind: SALES_QUOTES.kind,
        mob: SALES_QUOTES.mob.to_string(),
        incarnation: SALES_QUOTES.incarnation.to_string(),
        authority: SALES_QUOTES.authority.to_string(),
        seat_now: SeatNow::Seated,
        slot_seat_ended: false,
        rests_on_seat_end: false,
        earlier_seat: EarlierSeat::NotKnown,
    };
    invalid(&mut machine, known, Invalid::RowReference);

    // In the place of a row whose seat ended.
    let known = Input::Declare {
        row: row_ref(STAFFING.slot, 2),
        slot: PRICING_SECOND_SEAT.slot.to_string(),
        kind: PRICING_SECOND_SEAT.kind,
        mob: PRICING_SECOND_SEAT.mob.to_string(),
        incarnation: PRICING_SECOND_SEAT.incarnation.to_string(),
        authority: PRICING_SECOND_SEAT.authority.to_string(),
        seat_now: SeatNow::Seated,
        slot_seat_ended: true,
        rests_on_seat_end: false,
        earlier_seat: EarlierSeat::NotKnown,
    };
    invalid(&mut machine, known, Invalid::RowReference);
}

#[test]
fn no_row_is_declared_into_an_empty_slot_over_the_limit_of_its_kind() {
    let mut machine = opened(true, 1);
    read(&mut machine, 1, &[adopt(PRICING, 1)]);

    // One grant stands, and the limit is one: no second grant.
    let staffing = declare(&machine, STAFFING);
    refused(&mut machine, staffing, Refusal::TooManyRows);

    // The limit is counted for each kind: a succession is taken.
    let handover = declare(&machine, HANDOVER);
    assert_eq!(
        give(&mut machine, handover),
        vec![Effect::RecordWriteRequested {
            revision: 2,
            image: BTreeSet::from([row_ref(PRICING.slot, 1)]),
        }]
    );
    give(&mut machine, Input::WriteWritten);
    let second = Row {
        slot: "ops/succession/w2/kim/lee",
        ..HANDOVER
    };
    let second = declare(&machine, second);
    refused(&mut machine, second, Refusal::TooManyRows);

    // A replacement adds no row, and is taken at the limit.
    let replacing = declare_with(&machine, PRICING_SECOND_SEAT, SeatNow::Seated, true);
    assert_eq!(
        give(&mut machine, replacing),
        vec![Effect::RecordWriteRequested {
            revision: 3,
            image: BTreeSet::from([row_ref(HANDOVER.slot, 2)]),
        }]
    );
    give(&mut machine, Input::WriteWritten);
    assert_eq!(machine.state().grant_rows.len(), 1);

    // The same authority declared again is unchanged at the limit too.
    let again = declare(&machine, PRICING_SECOND_SEAT);
    answered_unchanged(&mut machine, again, Effect::RowStands { generation: 3 });
}

// ---------------------------------------------------------------------
// A withdrawal and the ends of a write
// ---------------------------------------------------------------------

#[test]
fn a_withdrawal_takes_the_row_out_of_the_image_at_once() {
    let pricing = row_ref(PRICING.slot, 1);
    let staffing = row_ref(STAFFING.slot, 2);
    let handover = row_ref(HANDOVER.slot, 3);
    let others = BTreeSet::from([staffing, handover]);
    let mut machine = three_rows();

    // A slot that holds no row: nothing to withdraw, nothing written.
    answered_unchanged(
        &mut machine,
        withdraw(SALES_QUOTES),
        Effect::NothingToWithdraw,
    );

    // The row leaves the image where the write begins, and the record
    // where the write is known to have written.
    assert_eq!(
        give(&mut machine, withdraw(PRICING)),
        vec![Effect::RecordWriteRequested {
            revision: 4,
            image: others.clone(),
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Writing);
    assert_eq!(state.open_withdrawn, BTreeSet::from([pricing.clone()]));
    assert!(state.open_declared.is_empty());
    assert!(state.declared_set.contains(&pricing));
    assert_eq!(image_of(&machine), others);

    assert_eq!(
        give(&mut machine, Input::WriteWritten),
        vec![Effect::WriteLanded {
            revision: 4,
            image: others.clone(),
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Read);
    assert_eq!(state.revision, 4);
    assert!(!state.row_slot.contains_key(&pricing));
    assert!(!state.slot_row.contains_key(PRICING.slot));
    assert!(!state.grant_rows.contains(&pricing));
    assert_eq!(state.declared_set, others);

    // The slot is empty now: a withdrawal of it finds nothing, and the
    // same authority declared again is a row of a new generation.
    answered_unchanged(&mut machine, withdraw(PRICING), Effect::NothingToWithdraw);
    let again = declare(&machine, PRICING);
    give(&mut machine, again);
    give(&mut machine, Input::WriteWritten);
    assert_eq!(
        machine.state().slot_row.get(PRICING.slot),
        Some(&row_ref(PRICING.slot, 5))
    );
}

#[test]
fn a_write_of_no_known_outcome_leaves_its_rows_open_until_the_record_is_read_again() {
    let pricing = row_ref(PRICING.slot, 1);
    let staffing = row_ref(STAFFING.slot, 2);
    let handover = row_ref(HANDOVER.slot, 3);
    let others = BTreeSet::from([staffing.clone(), handover.clone()]);
    let all = BTreeSet::from([pricing.clone(), staffing.clone(), handover.clone()]);

    // A withdrawal whose write did not say whether it committed: the row
    // stays out of the image, and stays open.
    let mut machine = three_rows();
    give(&mut machine, withdraw(PRICING));
    assert_eq!(
        give(&mut machine, Input::WriteOutcomeNotKnown),
        vec![Effect::WriteLeftOpen {
            image: others.clone(),
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Unresolved);
    assert_eq!(state.open_withdrawn, BTreeSet::from([pricing.clone()]));
    assert_eq!(state.staged_revision, 4);
    assert!(state.image_known);
    assert_eq!(state.image, others);

    // Nothing but a read is taken next.
    let staffing_again = declare(&machine, STAFFING);
    invalid(&mut machine, staffing_again, Invalid::OutOfOrder);
    invalid(&mut machine, withdraw(STAFFING), Invalid::OutOfOrder);
    invalid(
        &mut machine,
        release("ops", Some("ops-1"), MobNow::NoMob, ""),
        Invalid::OutOfOrder,
    );
    invalid(&mut machine, Input::WriteWritten, Invalid::OutOfOrder);
    invalid(&mut machine, Input::WriteNotWritten, Invalid::OutOfOrder);

    // The read decides. Where the write had not landed the row is in the
    // image again.
    let mut did_not_land = machine.fork();
    assert_eq!(
        read(
            &mut did_not_land,
            3,
            &[adopt(PRICING, 1), adopt(STAFFING, 2), adopt(HANDOVER, 3)],
        ),
        vec![Effect::RecordAdopted {
            revision: 3,
            image: all,
        }]
    );
    assert!(did_not_land.state().open_withdrawn.is_empty());
    assert_eq!(did_not_land.state().staged_revision, 0);
    // Where it had landed the row is gone.
    assert_eq!(
        read(&mut machine, 4, &[adopt(STAFFING, 2), adopt(HANDOVER, 3)]),
        vec![Effect::RecordAdopted {
            revision: 4,
            image: others.clone(),
        }]
    );
    assert!(!machine.state().row_slot.contains_key(&pricing));
    assert!(machine.state().open_withdrawn.is_empty());

    // A declaration whose write did not say whether it committed: the row
    // is in no image until the read finds it.
    let quotes = row_ref(SALES_QUOTES.slot, 5);
    let input = declare(&machine, SALES_QUOTES);
    give(&mut machine, input);
    assert_eq!(
        give(&mut machine, Input::WriteOutcomeNotKnown),
        vec![Effect::WriteLeftOpen {
            image: others.clone(),
        }]
    );
    assert_eq!(
        machine.state().open_declared,
        BTreeSet::from([quotes.clone()])
    );
    assert!(!machine.state().declared_set.contains(&quotes));

    let mut landed = machine.fork();
    assert_eq!(
        read(
            &mut landed,
            5,
            &[
                adopt(STAFFING, 2),
                adopt(HANDOVER, 3),
                adopt(SALES_QUOTES, 5)
            ],
        ),
        vec![Effect::RecordAdopted {
            revision: 5,
            image: BTreeSet::from([staffing, handover, quotes.clone()]),
        }]
    );
    assert!(landed.state().open_declared.is_empty());
    assert_eq!(
        read(&mut machine, 4, &[adopt(STAFFING, 2), adopt(HANDOVER, 3)]),
        vec![Effect::RecordAdopted {
            revision: 4,
            image: others,
        }]
    );
    assert!(!machine.state().row_slot.contains_key(&quotes));

    // A read that fails over an open write states no image.
    let mut failed = three_rows();
    give(&mut failed, withdraw(PRICING));
    give(&mut failed, Input::WriteOutcomeNotKnown);
    taken(&mut failed, Input::BeginRecordRead);
    assert_eq!(
        give(
            &mut failed,
            Input::EndRecordRead {
                revision: 0,
                readable: false,
                speaking: Speaking::Speaks,
            }
        ),
        vec![Effect::RecordHeldNotReadable]
    );
    assert!(!failed.state().image_known);
    assert!(failed.state().open_withdrawn.is_empty());
}

// ---------------------------------------------------------------------
// A release with a mob
// ---------------------------------------------------------------------

/// A run that read the three rows of the first incarnation of `ops`, one
/// of its second, and one of `sales`, at revision 5.
fn two_mobs() -> Authority {
    read_run(
        5,
        &[
            adopt(PRICING, 1),
            adopt(STAFFING, 2),
            adopt(HANDOVER, 3),
            adopt(PRICING_LATER_MOB, 4),
            adopt(SALES_QUOTES, 5),
        ],
    )
}

#[test]
fn a_release_takes_out_the_rows_of_the_ended_incarnation() {
    let first = [
        row_ref(PRICING.slot, 1),
        row_ref(STAFFING.slot, 2),
        row_ref(HANDOVER.slot, 3),
    ];
    let later = row_ref(PRICING_LATER_MOB.slot, 4);
    let sales = row_ref(SALES_QUOTES.slot, 5);

    // The first incarnation of `ops` ended and no mob stands under the
    // id: its three rows leave, a grant and a succession alike; the row of
    // the later incarnation and the row of another mob stay.
    let mut machine = two_mobs();
    assert_eq!(
        give(
            &mut machine,
            release("ops", Some("ops-1"), MobNow::NoMob, "")
        ),
        vec![Effect::RecordWriteRequested {
            revision: 6,
            image: BTreeSet::from([later.clone(), sales.clone()]),
        }]
    );
    assert_eq!(phase(&machine), Phase::Writing);
    assert_eq!(machine.state().open_withdrawn, set(&first));
    assert_eq!(
        give(&mut machine, Input::WriteWritten),
        vec![Effect::WriteLanded {
            revision: 6,
            image: BTreeSet::from([later.clone(), sales.clone()]),
        }]
    );
    let state = machine.state();
    assert_eq!(
        state.declared_set,
        BTreeSet::from([later.clone(), sales.clone()])
    );
    assert!(state.succession_rows.is_empty());
    assert!(!state.slot_row.contains_key(PRICING.slot));

    // The ended incarnation is not known and no mob stands: every row of
    // the mob leaves.
    let mut all_of_ops = two_mobs();
    assert_eq!(
        give(&mut all_of_ops, release("ops", None, MobNow::NoMob, "")),
        vec![Effect::RecordWriteRequested {
            revision: 6,
            image: BTreeSet::from([sales.clone()]),
        }]
    );

    // The ended incarnation is not known and a later one stands: the rows
    // of every other incarnation leave, the rows of the one that stands
    // stay.
    let mut a_later_stands = two_mobs();
    assert_eq!(
        give(
            &mut a_later_stands,
            release("ops", None, MobNow::Stands, "ops-2")
        ),
        vec![Effect::RecordWriteRequested {
            revision: 6,
            image: BTreeSet::from([later, sales]),
        }]
    );
    assert_eq!(a_later_stands.state().open_withdrawn, set(&first));

    // The incarnation that ended stands still: its rows are kept. So are
    // all where the record holds no row of the incarnation that ended, or
    // of the mob at all, whatever was read of the mob that stands.
    let mut kept = two_mobs();
    let all = kept.state().declared_set.clone();
    for nothing_leaves in [
        release("ops", Some("ops-1"), MobNow::Stands, "ops-1"),
        release("ops", Some("ops-3"), MobNow::NoMob, ""),
        release("ops", Some("ops-3"), MobNow::NotKnown, ""),
        release("legal", None, MobNow::NoMob, ""),
        release("legal", None, MobNow::NotKnown, ""),
    ] {
        answered_unchanged(
            &mut kept,
            nothing_leaves,
            Effect::RowsKept { image: all.clone() },
        );
    }

    // A release in a run whose records keep nothing is refused: such a run
    // writes no record.
    let mut keeps_nothing = opened(false, 8);
    read(&mut keeps_nothing, 0, &[]);
    refused(
        &mut keeps_nothing,
        release("ops", None, MobNow::NoMob, ""),
        Refusal::RecordsKeepNothing,
    );
}

// ---------------------------------------------------------------------
// Totality
// ---------------------------------------------------------------------

#[test]
fn every_phase_answers_every_input() {
    let closed = Authority::new();
    let not_read = speaking(8);
    let mut reading = three_rows();
    taken(&mut reading, Input::BeginRecordRead);
    let read_phase = three_rows();
    let mut not_readable = speaking(8);
    taken(&mut not_readable, Input::BeginRecordRead);
    give(
        &mut not_readable,
        Input::EndRecordRead {
            revision: 0,
            readable: false,
            speaking: Speaking::Speaks,
        },
    );
    let mut writing = three_rows();
    give(&mut writing, withdraw(PRICING));
    let mut unresolved = three_rows();
    give(&mut unresolved, withdraw(PRICING));
    give(&mut unresolved, Input::WriteOutcomeNotKnown);
    let rows = [adopt(PRICING, 1), adopt(STAFFING, 2), adopt(HANDOVER, 3)];
    let mut read_by_a_candidate = speaking(8);
    read_as(&mut read_by_a_candidate, 3, &rows, Speaking::DoesNotSpeak);
    let mut read_without_the_speaking = speaking(8);
    read_as(&mut read_without_the_speaking, 3, &rows, Speaking::NotRead);
    let machines = [
        (Phase::Closed, closed),
        (Phase::NotRead, not_read),
        (Phase::Reading, reading),
        (Phase::Read, read_phase),
        (Phase::Read, read_by_a_candidate),
        (Phase::Read, read_without_the_speaking),
        (Phase::NotReadable, not_readable),
        (Phase::Writing, writing),
        (Phase::Unresolved, unresolved),
    ];

    for (expected, machine) in machines {
        assert_eq!(phase(&machine), expected);
        let inputs = vec![
            Input::Open {
                keeps_document: true,
                row_limit: 8,
            },
            Input::BeginRecordRead,
            adopt(SALES_QUOTES, 1),
            adopt(SALES_QUOTES, 0),
            adopt_used(SALES_QUOTES, 1),
            end_of_read(3, true, Speaking::DoesNotSpeak),
            end_of_read(3, true, Speaking::NotRead),
            declare_resting(
                &machine,
                SALES_QUOTES,
                SeatNow::Seated,
                EarlierSeat::NotEnded,
            ),
            declare_resting(&machine, SALES_QUOTES, SeatNow::Seated, EarlierSeat::Ended),
            use_row(HANDOVER, 3),
            use_row(PRICING, 1),
            use_row(SALES_QUOTES, 1),
            Input::EndRecordRead {
                revision: 3,
                readable: true,
                speaking: Speaking::Speaks,
            },
            Input::EndRecordRead {
                revision: 0,
                readable: false,
                speaking: Speaking::Speaks,
            },
            declare(&machine, PRICING),
            declare(&machine, PRICING_SECOND_SEAT),
            declare_with(&machine, PRICING_SECOND_SEAT, SeatNow::Seated, true),
            declare(&machine, SALES_QUOTES),
            declare_with(&machine, SALES_QUOTES, SeatNow::NotSeated, false),
            declare_with(&machine, SALES_QUOTES, SeatNow::NotKnown, false),
            withdraw(PRICING),
            withdraw(SALES_QUOTES),
            release("ops", Some("ops-1"), MobNow::NoMob, ""),
            release("ops", None, MobNow::NotKnown, ""),
            release("ops", None, MobNow::Stands, "ops-1"),
            Input::WriteWritten,
            Input::WriteNotWritten,
            Input::WriteOutcomeNotKnown,
        ];
        for input in inputs {
            let mut fork = machine.fork();
            let answered = WorkDeclaredRowsLifecycleMachineMutator::apply(&mut fork, input.clone());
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
// What each read states of the launch
// ---------------------------------------------------------------------

#[test]
fn whether_the_launch_speaks_is_stated_by_each_read_and_kept_by_none() {
    let rows = [adopt(PRICING, 1), adopt(HANDOVER, 2)];
    let all = BTreeSet::from([row_ref(PRICING.slot, 1), row_ref(HANDOVER.slot, 2)]);
    let mut machine = speaking(8);
    assert_eq!(machine.state().speaking, Speaking::NotRead);

    // A read that did not state it: the rows are the record, nothing is
    // held of the launch, no image is stated, and every change is refused.
    assert_eq!(
        read_as(&mut machine, 2, &rows, Speaking::NotRead),
        vec![Effect::RecordAdoptedNoImage { revision: 2 }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Read);
    assert_eq!(state.speaking, Speaking::NotRead);
    assert_eq!(state.declared_set, all);
    assert_eq!(state.revision, 2);
    assert!(!state.image_known, "no image is stated");
    assert!(state.image.is_empty());
    let staffing = declare(&machine, STAFFING);
    refused(&mut machine, staffing, Refusal::SpeakingNotRead);
    refused(&mut machine, withdraw(PRICING), Refusal::SpeakingNotRead);
    refused(&mut machine, use_row(HANDOVER, 2), Refusal::SpeakingNotRead);
    refused(
        &mut machine,
        release("ops", Some("ops-1"), MobNow::NoMob, ""),
        Refusal::SpeakingNotRead,
    );

    // The next read states that the launch speaks: the image is stated.
    assert_eq!(
        read_as(&mut machine, 2, &rows, Speaking::Speaks),
        vec![Effect::RecordAdopted {
            revision: 2,
            image: all.clone(),
        }]
    );
    assert_eq!(machine.state().speaking, Speaking::Speaks);

    // What a read stated is dropped where the next read begins: nothing
    // is held of the launch while the rows are handed in.
    taken(&mut machine, Input::BeginRecordRead);
    assert_eq!(machine.state().speaking, Speaking::NotRead);
    for row in &rows {
        taken(&mut machine, row.clone());
    }
    // That read states that the launch does not speak: an image of no
    // row, and a change is refused as a candidate's.
    assert_eq!(
        give(&mut machine, end_of_read(2, true, Speaking::DoesNotSpeak)),
        vec![Effect::RecordAdopted {
            revision: 2,
            image: BTreeSet::new(),
        }]
    );
    assert_eq!(machine.state().speaking, Speaking::DoesNotSpeak);
    assert!(machine.state().image_known);
    let staffing = declare(&machine, STAFFING);
    refused(&mut machine, staffing, Refusal::CandidateLaunch);

    // Not stated again: refused again, and no image.
    assert_eq!(
        read_as(&mut machine, 2, &rows, Speaking::NotRead),
        vec![Effect::RecordAdoptedNoImage { revision: 2 }]
    );
    assert!(!machine.state().image_known);
    let staffing = declare(&machine, STAFFING);
    refused(&mut machine, staffing, Refusal::SpeakingNotRead);

    // A read that speaks takes the change: the run was marked by neither.
    read_as(&mut machine, 2, &rows, Speaking::Speaks);
    let staffing = declare(&machine, STAFFING);
    assert_eq!(
        give(&mut machine, staffing),
        vec![Effect::RecordWriteRequested {
            revision: 3,
            image: all,
        }]
    );

    // A read that failed holds nothing of the launch, whatever it stated.
    let mut failed = three_rows();
    taken(&mut failed, Input::BeginRecordRead);
    assert_eq!(
        give(&mut failed, end_of_read(0, false, Speaking::Speaks)),
        vec![Effect::RecordHeldNotReadable]
    );
    assert_eq!(failed.state().speaking, Speaking::NotRead);
}

#[test]
fn a_read_is_taken_over_a_write_under_way_as_its_end_with_no_known_outcome() {
    let rows = [adopt(PRICING, 1), adopt(STAFFING, 2), adopt(HANDOVER, 3)];
    let all = BTreeSet::from([
        row_ref(PRICING.slot, 1),
        row_ref(STAFFING.slot, 2),
        row_ref(HANDOVER.slot, 3),
    ]);

    // A withdrawal is inside its write, and the end of that write is
    // never reported. A read is taken, and begins as it begins over a
    // write that ended with no known outcome: nothing is open, no row is
    // held, no image is stated.
    let mut machine = three_rows();
    give(&mut machine, withdraw(PRICING));
    assert_eq!(phase(&machine), Phase::Writing);
    taken(&mut machine, Input::BeginRecordRead);
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Reading);
    assert_eq!(state.staged_revision, 0);
    assert!(state.open_withdrawn.is_empty() && state.open_declared.is_empty());
    assert!(state.row_slot.is_empty());
    assert!(!state.image_known);
    let mut unresolved = three_rows();
    give(&mut unresolved, withdraw(PRICING));
    give(&mut unresolved, Input::WriteOutcomeNotKnown);
    taken(&mut unresolved, Input::BeginRecordRead);
    assert_eq!(
        machine.state(),
        unresolved.state(),
        "the write's end is taken as not known"
    );

    // The read decides: the write had not landed.
    for row in &rows {
        taken(&mut machine, row.clone());
    }
    assert_eq!(
        give(&mut machine, end_of_read(3, true, Speaking::Speaks)),
        vec![Effect::RecordAdopted {
            revision: 3,
            image: all.clone(),
        }]
    );
    // An end reported late for that write is no input any more.
    invalid(&mut machine, Input::WriteWritten, Invalid::OutOfOrder);
    invalid(&mut machine, Input::WriteNotWritten, Invalid::OutOfOrder);
    invalid(
        &mut machine,
        Input::WriteOutcomeNotKnown,
        Invalid::OutOfOrder,
    );

    // Over a declaration inside its write too, where the read finds that
    // the write landed.
    let quotes = declare(&machine, SALES_QUOTES);
    give(&mut machine, quotes);
    assert_eq!(phase(&machine), Phase::Writing);
    let mut landed = all;
    landed.insert(row_ref(SALES_QUOTES.slot, 4));
    assert_eq!(
        read(
            &mut machine,
            4,
            &[
                adopt(PRICING, 1),
                adopt(STAFFING, 2),
                adopt(HANDOVER, 3),
                adopt(SALES_QUOTES, 4)
            ],
        ),
        vec![Effect::RecordAdopted {
            revision: 4,
            image: landed,
        }]
    );
    assert!(machine.state().open_declared.is_empty());
}

// ---------------------------------------------------------------------
// A use
// ---------------------------------------------------------------------

#[test]
fn a_succession_row_is_used_once_and_never_answered_as_unchanged_again() {
    let pricing = row_ref(PRICING.slot, 1);
    let staffing = row_ref(STAFFING.slot, 2);
    let handover = row_ref(HANDOVER.slot, 3);
    let others = BTreeSet::from([pricing.clone(), staffing.clone()]);
    let all = BTreeSet::from([pricing, staffing, handover.clone()]);
    let mut machine = three_rows();

    // A use names the generation it stood on: one the slot does not hold,
    // and a slot that holds no row, are refused. A grant is no row a
    // take-over uses.
    refused(&mut machine, use_row(HANDOVER, 2), Refusal::NoSuchRow);
    refused(&mut machine, use_row(SALES_QUOTES, 1), Refusal::NoSuchRow);
    invalid(&mut machine, use_row(PRICING, 1), Invalid::NotASuccession);

    // The use is a write at the next revision, and the row leaves the
    // image where that write begins.
    assert_eq!(
        give(&mut machine, use_row(HANDOVER, 3)),
        vec![Effect::RecordWriteRequested {
            revision: 4,
            image: others.clone(),
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Writing);
    assert_eq!(state.open_used, BTreeSet::from([handover.clone()]));
    assert!(state.open_declared.is_empty() && state.open_withdrawn.is_empty());
    assert!(state.used_rows.is_empty(), "not used until written");

    // Known not to have written: the row is not used, is in the image
    // again, and the same use is taken again.
    let mut not_written = machine.fork();
    assert_eq!(
        give(&mut not_written, Input::WriteNotWritten),
        vec![Effect::WriteDidNotLand { image: all }]
    );
    assert!(not_written.state().used_rows.is_empty());
    assert!(not_written.state().open_used.is_empty());
    assert_eq!(
        give(&mut not_written, use_row(HANDOVER, 3)),
        vec![Effect::RecordWriteRequested {
            revision: 4,
            image: others.clone(),
        }]
    );

    // No known outcome: the row stays out of the image, and the read that
    // finds the record states it as used keeps it out.
    let mut open = machine.fork();
    assert_eq!(
        give(&mut open, Input::WriteOutcomeNotKnown),
        vec![Effect::WriteLeftOpen {
            image: others.clone(),
        }]
    );
    assert_eq!(
        read(
            &mut open,
            4,
            &[
                adopt(PRICING, 1),
                adopt(STAFFING, 2),
                adopt_used(HANDOVER, 3)
            ],
        ),
        vec![Effect::RecordAdopted {
            revision: 4,
            image: others.clone(),
        }]
    );
    assert_eq!(open.state().used_rows, BTreeSet::from([handover.clone()]));
    assert!(open.state().open_used.is_empty());

    // Known to have written: the row is used, stays in the record, and is
    // in no image. A second use is refused.
    assert_eq!(
        give(&mut machine, Input::WriteWritten),
        vec![Effect::WriteLanded {
            revision: 4,
            image: others.clone(),
        }]
    );
    let state = machine.state();
    assert_eq!(state.used_rows, BTreeSet::from([handover.clone()]));
    assert!(state.declared_set.contains(&handover));
    assert_eq!(state.slot_row.get(HANDOVER.slot), Some(&handover));
    refused(&mut machine, use_row(HANDOVER, 3), Refusal::AlreadyUsed);

    // The same declaration again over the used row is never "unchanged":
    // it is a new row of a new generation in the place of the used one.
    let anew = row_ref(HANDOVER.slot, 5);
    let again = declare(&machine, HANDOVER);
    assert_eq!(
        give(&mut machine, again),
        vec![Effect::RecordWriteRequested {
            revision: 5,
            image: others.clone(),
        }]
    );
    assert_eq!(
        machine.state().open_declared,
        BTreeSet::from([anew.clone()])
    );
    assert_eq!(
        machine.state().open_withdrawn,
        BTreeSet::from([handover.clone()])
    );
    let mut with_the_new_row = others.clone();
    with_the_new_row.insert(anew);
    assert_eq!(
        give(&mut machine, Input::WriteWritten),
        vec![Effect::WriteLanded {
            revision: 5,
            image: with_the_new_row,
        }]
    );
    assert!(machine.state().used_rows.is_empty());
    assert!(!machine.state().row_slot.contains_key(&handover));

    // The used generation is refused for good; the new one is used once.
    refused(&mut machine, use_row(HANDOVER, 3), Refusal::NoSuchRow);
    assert_eq!(
        give(&mut machine, use_row(HANDOVER, 5)),
        vec![Effect::RecordWriteRequested {
            revision: 6,
            image: others,
        }]
    );
    give(&mut machine, Input::WriteWritten);
    refused(&mut machine, use_row(HANDOVER, 5), Refusal::AlreadyUsed);

    // A release takes a used row out as any other row.
    assert_eq!(
        give(
            &mut machine,
            release("ops", Some("ops-1"), MobNow::NoMob, "")
        ),
        vec![Effect::RecordWriteRequested {
            revision: 7,
            image: BTreeSet::new(),
        }]
    );
    give(&mut machine, Input::WriteWritten);
    assert!(machine.state().used_rows.is_empty());
    assert!(machine.state().declared_set.is_empty());

    // A record that states a grant as used is no record.
    let mut no_record = speaking(8);
    taken(&mut no_record, Input::BeginRecordRead);
    taken(&mut no_record, adopt_used(PRICING, 1));
    assert!(no_record.state().read_malformed);
    assert_eq!(
        give(&mut no_record, end_of_read(1, true, Speaking::Speaks)),
        vec![Effect::RecordHeldNotReadable]
    );

    // A use is refused where every change is: in a run whose records keep
    // nothing, and over a record that could not be read.
    let mut keeps_nothing = opened(false, 8);
    read(&mut keeps_nothing, 0, &[]);
    refused(
        &mut keeps_nothing,
        use_row(HANDOVER, 3),
        Refusal::RecordsKeepNothing,
    );
    refused(
        &mut no_record,
        use_row(HANDOVER, 3),
        Refusal::RecordNotReadable,
    );
}

// ---------------------------------------------------------------------
// An owed release
// ---------------------------------------------------------------------

#[test]
fn a_release_that_could_not_read_the_standing_is_owed_until_one_that_can_settles_it() {
    let first = [
        row_ref(PRICING.slot, 1),
        row_ref(STAFFING.slot, 2),
        row_ref(HANDOVER.slot, 3),
    ];
    let later = row_ref(PRICING_LATER_MOB.slot, 4);
    let sales = row_ref(SALES_QUOTES.slot, 5);
    let rest = BTreeSet::from([later, sales.clone()]);
    let rows = [
        adopt(PRICING, 1),
        adopt(STAFFING, 2),
        adopt(HANDOVER, 3),
        adopt(PRICING_LATER_MOB, 4),
        adopt(SALES_QUOTES, 5),
    ];

    // The ended incarnation is known and it could not be read whether a
    // mob stands under the id: the rows are kept in the record, the
    // release is owed, and they leave the image at once.
    let mut machine = two_mobs();
    let all = machine.state().declared_set.clone();
    assert_eq!(
        give(
            &mut machine,
            release("ops", Some("ops-1"), MobNow::NotKnown, "")
        ),
        vec![Effect::ReleaseOwed {
            image: rest.clone(),
        }]
    );
    let state = machine.state();
    assert_eq!(phase(&machine), Phase::Read, "nothing is written");
    assert_eq!(state.release_owed, set(&first));
    assert_eq!(state.declared_set, all, "no row left the record");
    assert_eq!(state.revision, 5);
    assert_eq!(state.staged_revision, 0);

    // An owed row is in force for nobody: no take-over uses it.
    refused(&mut machine, use_row(HANDOVER, 3), Refusal::ReleaseOwed);
    // Nor is the same declaration again answered "unchanged": that would
    // say a row stands that is in no image.
    let again = declare(&machine, PRICING);
    refused(&mut machine, again, Refusal::ReleaseOwed);

    // It is kept across a read of the record, whose image is without the
    // owed rows.
    assert_eq!(
        read(&mut machine, 5, &rows),
        vec![Effect::RecordAdopted {
            revision: 5,
            image: rest.clone(),
        }]
    );
    assert_eq!(machine.state().release_owed, set(&first));

    // A release that names another incarnation does not settle it.
    assert_eq!(
        give(
            &mut machine,
            release("ops", Some("ops-2"), MobNow::Stands, "ops-2")
        ),
        vec![Effect::RowsKept {
            image: rest.clone(),
        }]
    );
    assert_eq!(machine.state().release_owed, set(&first));

    // Another incarnation stands under the id now, and the release names
    // the one that ended: the release is written for the owed rows of the
    // ended incarnation alone, and they stay owed, and out of the image,
    // until that write is known to have written.
    let mut another_stands = machine.fork();
    assert_eq!(
        give(
            &mut another_stands,
            release("ops", Some("ops-1"), MobNow::Stands, "ops-2")
        ),
        vec![Effect::RecordWriteRequested {
            revision: 6,
            image: rest.clone(),
        }]
    );
    assert_eq!(another_stands.state().open_withdrawn, set(&first));
    assert_eq!(another_stands.state().release_owed, set(&first));
    assert_eq!(
        give(&mut another_stands, Input::WriteWritten),
        vec![Effect::WriteLanded {
            revision: 6,
            image: rest.clone(),
        }]
    );
    assert!(another_stands.state().release_owed.is_empty());

    // Where the ended incarnation is not known either, every row of the
    // mob is owed.
    let mut not_known = machine.fork();
    assert_eq!(
        give(&mut not_known, release("ops", None, MobNow::NotKnown, "")),
        vec![Effect::ReleaseOwed {
            image: BTreeSet::from([sales]),
        }]
    );
    assert_eq!(not_known.state().release_owed.len(), 4);
    // The mixed case: a release that reads the standing takes out the rows
    // of the incarnations that ended and, in the same step, settles the
    // owed row it keeps, whose own incarnation stands. The rows that leave
    // stay owed until that write is known to have written.
    assert_eq!(
        give(
            &mut not_known,
            release("ops", None, MobNow::Stands, "ops-2")
        ),
        vec![Effect::RecordWriteRequested {
            revision: 6,
            image: rest.clone(),
        }]
    );
    assert_eq!(not_known.state().open_withdrawn, set(&first));
    assert_eq!(
        not_known.state().release_owed,
        set(&first),
        "the kept row is settled in the step that takes the others out"
    );
    assert_eq!(
        give(&mut not_known, Input::WriteWritten),
        vec![Effect::WriteLanded {
            revision: 6,
            image: rest.clone(),
        }]
    );
    assert!(not_known.state().release_owed.is_empty());

    // Asked again where the standing reads, and no mob stands: the write
    // takes the owed rows out. They stay owed, and out of the image, until
    // that write is known to have written.
    assert_eq!(
        give(
            &mut machine,
            release("ops", Some("ops-1"), MobNow::NoMob, "")
        ),
        vec![Effect::RecordWriteRequested {
            revision: 6,
            image: rest.clone(),
        }]
    );
    assert_eq!(machine.state().open_withdrawn, set(&first));
    assert_eq!(machine.state().release_owed, set(&first));
    let mut not_written = machine.fork();
    assert_eq!(
        give(&mut not_written, Input::WriteNotWritten),
        vec![Effect::WriteDidNotLand {
            image: rest.clone(),
        }]
    );
    assert_eq!(not_written.state().release_owed, set(&first));
    assert_eq!(
        give(&mut machine, Input::WriteWritten),
        vec![Effect::WriteLanded {
            revision: 6,
            image: rest.clone(),
        }]
    );
    assert!(machine.state().release_owed.is_empty());

    // The other way: asked again, the incarnation said to have ended is
    // read to stand. Its rows are kept, are in the image again, and
    // nothing is owed.
    let mut stands = two_mobs();
    give(
        &mut stands,
        release("ops", Some("ops-1"), MobNow::NotKnown, ""),
    );
    assert_eq!(
        give(
            &mut stands,
            release("ops", Some("ops-1"), MobNow::Stands, "ops-1")
        ),
        vec![Effect::RowsKept { image: all }]
    );
    assert!(stands.state().release_owed.is_empty());

    // An owed row that is withdrawn is owed no more.
    let mut withdrawn = two_mobs();
    give(
        &mut withdrawn,
        release("ops", Some("ops-1"), MobNow::NotKnown, ""),
    );
    assert_eq!(
        give(&mut withdrawn, withdraw(PRICING)),
        vec![Effect::RecordWriteRequested {
            revision: 6,
            image: rest.clone(),
        }]
    );
    give(&mut withdrawn, Input::WriteWritten);
    assert_eq!(
        withdrawn.state().release_owed,
        BTreeSet::from([row_ref(STAFFING.slot, 2), row_ref(HANDOVER.slot, 3)])
    );

    // A read that failed keeps what is owed, and the next read that ends
    // as a record leaves the owed rows out of its image. A row the record
    // no longer holds is owed no more.
    let mut failed = two_mobs();
    give(
        &mut failed,
        release("ops", Some("ops-1"), MobNow::NotKnown, ""),
    );
    taken(&mut failed, Input::BeginRecordRead);
    assert_eq!(
        give(&mut failed, end_of_read(0, false, Speaking::Speaks)),
        vec![Effect::RecordHeldNotReadable]
    );
    assert_eq!(failed.state().release_owed, set(&first));
    assert_eq!(
        read(&mut failed, 6, &rows[1..]),
        vec![Effect::RecordAdopted {
            revision: 6,
            image: rest,
        }]
    );
    assert_eq!(
        failed.state().release_owed,
        BTreeSet::from([row_ref(STAFFING.slot, 2), row_ref(HANDOVER.slot, 3)])
    );

    // An owed row is still a row of the record: it counts against the
    // limit of its kind until it leaves.
    let mut full = opened(true, 1);
    read(&mut full, 1, &[adopt(PRICING, 1)]);
    give(
        &mut full,
        release("ops", Some("ops-1"), MobNow::NotKnown, ""),
    );
    let quotes = declare(&full, SALES_QUOTES);
    refused(&mut full, quotes, Refusal::TooManyRows);
}

// ---------------------------------------------------------------------
// What a succession rests on
// ---------------------------------------------------------------------

#[test]
fn a_succession_on_the_earlier_seats_end_is_declared_only_where_that_seat_ended() {
    let second = Row {
        slot: "ops/succession/w2/kim/lee",
        ..HANDOVER
    };
    let mut machine = three_rows();
    let all = machine.state().declared_set.clone();

    // The earlier seat stands, or the mob cannot tell: refused. The roster
    // could not be read for it: refused as a seat that could not be read.
    let stands = declare_resting(&machine, second, SeatNow::Seated, EarlierSeat::NotEnded);
    refused(&mut machine, stands, Refusal::EarlierSeatNotEnded);
    let not_known = declare_resting(&machine, second, SeatNow::Seated, EarlierSeat::NotKnown);
    refused(&mut machine, not_known, Refusal::SeatNotKnown);

    // It is asked before the slot is looked at: over the same authority
    // too. And the declared member's own seat is asked before it.
    let same = declare_resting(&machine, HANDOVER, SeatNow::Seated, EarlierSeat::NotEnded);
    refused(&mut machine, same, Refusal::EarlierSeatNotEnded);
    let not_seated = declare_resting(&machine, second, SeatNow::NotSeated, EarlierSeat::NotEnded);
    refused(&mut machine, not_seated, Refusal::MemberNotSeated);

    // The mob's record says the earlier seat ended: the row is declared.
    let ended = declare_resting(&machine, second, SeatNow::Seated, EarlierSeat::Ended);
    assert_eq!(
        give(&mut machine, ended),
        vec![Effect::RecordWriteRequested {
            revision: 4,
            image: all.clone(),
        }]
    );
    give(&mut machine, Input::WriteWritten);
    assert_eq!(machine.state().succession_rows.len(), 2);

    // A declaration that does not rest on the earlier seat's end is not
    // asked of it: whatever is said of that seat, it is taken.
    let moved = Row {
        slot: "ops/succession/w3/kim/lee",
        ..HANDOVER
    };
    let moved = declare(&machine, moved);
    assert_eq!(
        give(&mut machine, moved),
        vec![Effect::RecordWriteRequested {
            revision: 5,
            image: machine_image_after(&all, &row_ref(second.slot, 4)),
        }]
    );
}

/// `image` with `row` in it.
fn machine_image_after(image: &BTreeSet<String>, row: &str) -> BTreeSet<String> {
    let mut image = image.clone();
    image.insert(row.to_string());
    image
}
