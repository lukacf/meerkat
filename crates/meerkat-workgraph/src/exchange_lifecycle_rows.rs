//! Rows of the work exchange lifecycle's typed shell.
//!
//! The decisions are the machine's and have their own rows beside the
//! machine. These rows drive the shell the way the owner of a host's
//! exchange does (the run, the record's read, a declaration, an apply's
//! write and its ends, a settle, a load, the questions) and check what the
//! shell itself does: that a typed value handed in reads back as the same
//! typed value, that the record it says to write is the record the machine
//! then holds, that a seat an apply pinned is answered as that seat, and
//! that a refusal and a fault are told apart.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};

use meerkat_core::service::MobIncarnationId;

use crate::exchange_lifecycle::{
    WorkExchangeApplyOutcome, WorkExchangeAuthority, WorkExchangeDeclaration,
    WorkExchangeDeclarationVerdict, WorkExchangeDeclaredRow, WorkExchangeFault,
    WorkExchangeGraphReading, WorkExchangeLaunchAnswer, WorkExchangeLaunchRefusal,
    WorkExchangeLaunchStanding, WorkExchangeLifecycle, WorkExchangeLifecycleInvalid,
    WorkExchangeLifecycleRefusal, WorkExchangeMember, WorkExchangeOfferAnswer, WorkExchangeRecord,
    WorkExchangeRecordAnswer, WorkExchangeRecordRead, WorkExchangeRecordReading,
    WorkExchangeRowAnswer, WorkExchangeRowKey, WorkExchangeRowOfferers, WorkExchangeRowRoute,
    WorkExchangeRowUse, WorkExchangeRowUseAnswer, WorkExchangeSeatMark, WorkExchangeSeatsRead,
    WorkExchangeTableAnswer, WorkExchangeTableRow, WorkExchangeTableStanding, WorkExchangeWriteEnd,
    WorkExchangeWriteEndAnswer,
};
use crate::order::{WorkExchangeId, WorkMemberSeat};

/// The authorities a declaration declares, as an apply states them before
/// the record is read.
fn authorities(
    declaration: &WorkExchangeDeclaration,
) -> impl Iterator<Item = &WorkExchangeAuthority> {
    declaration.rows().map(|row| &row.authority)
}

fn pair(id: &str) -> WorkExchangeId {
    WorkExchangeId::new(id).expect("a pair id")
}

fn key(id: &str, generation: u64) -> WorkExchangeRowKey {
    WorkExchangeRowKey::new(pair(id), generation)
}

fn names(members: &[&str]) -> BTreeSet<String> {
    members.iter().map(|name| (*name).to_string()).collect()
}

/// `sales` lets its member `ana` offer to `kim` of `ops`.
fn to_ops() -> WorkExchangeAuthority {
    WorkExchangeAuthority::new(
        pair("to-ops"),
        "sales",
        WorkExchangeRowOfferers::Members(names(&["ana"])),
        "ops",
        "kim",
        WorkExchangeRowRoute::SameHost,
    )
}

/// `sales` lets every member offer to `acceptor` of `legal`.
fn to_legal(acceptor: &str) -> WorkExchangeAuthority {
    WorkExchangeAuthority::new(
        pair("to-legal"),
        "sales",
        WorkExchangeRowOfferers::EveryMember,
        "legal",
        acceptor,
        WorkExchangeRowRoute::SameHost,
    )
}

fn in_force(authority: WorkExchangeAuthority, generation: u64) -> WorkExchangeTableRow {
    WorkExchangeTableRow::new(authority, generation, WorkExchangeTableStanding::InForce)
}

fn withdrawn(authority: WorkExchangeAuthority, generation: u64, at: u64) -> WorkExchangeTableRow {
    WorkExchangeTableRow::new(
        authority,
        generation,
        WorkExchangeTableStanding::Withdrawn { at },
    )
}

fn declaration(revision: u64, rows: Vec<WorkExchangeAuthority>) -> WorkExchangeDeclaration {
    WorkExchangeDeclaration::new(
        revision,
        rows.into_iter()
            .map(|authority| WorkExchangeDeclaredRow::new(authority, true)),
    )
    .expect("one row for a pair id")
}

fn mark(mob: &str, name: &str, seat: WorkMemberSeat) -> WorkExchangeSeatMark {
    WorkExchangeSeatMark::new(WorkExchangeMember::new(mob, name), seat)
}

fn loads(numbers: &[(&str, u64)]) -> BTreeMap<String, u64> {
    numbers
        .iter()
        .map(|(mob, number)| ((*mob).to_string(), *number))
        .collect()
}

/// The seats of the four members the two rows name.
struct Seats {
    kim: WorkMemberSeat,
    lee: WorkMemberSeat,
    ana: WorkMemberSeat,
    ben: WorkMemberSeat,
}

impl Seats {
    fn new() -> Self {
        Self {
            kim: WorkMemberSeat::new(MobIncarnationId::mint(), 1),
            lee: WorkMemberSeat::new(MobIncarnationId::mint(), 4),
            ana: WorkMemberSeat::new(MobIncarnationId::mint(), 2),
            ben: WorkMemberSeat::new(MobIncarnationId::mint(), 7),
        }
    }

    fn read(&self) -> WorkExchangeSeatsRead {
        WorkExchangeSeatsRead::new(
            vec![mark("ops", "kim", self.kim), mark("legal", "lee", self.lee)],
            vec![
                mark("sales", "ana", self.ana),
                mark("sales", "ben", self.ben),
            ],
            loads(&[("ops", 1), ("legal", 1), ("sales", 3)]),
        )
    }

    fn loads_now() -> BTreeMap<String, u64> {
        loads(&[("ops", 1), ("legal", 1), ("sales", 3)])
    }
}

/// A run that speaks, over a record of `record`.
fn run_over(record: WorkExchangeRecordRead) -> WorkExchangeLifecycle {
    let mut exchange = WorkExchangeLifecycle::new();
    exchange.open(true, true, 2).expect("the run opens");
    exchange
        .adopt_record(&record)
        .expect("a read")
        .expect("no refusal");
    exchange
}

/// A run whose launch applied both rows at revision 1, and that pinned the
/// four seats by an apply of the same declaration.
fn applied_run(seats: &Seats) -> WorkExchangeLifecycle {
    let mut exchange = run_over(WorkExchangeRecordRead::NoDocument);
    let declared = declaration(1, vec![to_ops(), to_legal("lee")]);
    assert_eq!(
        exchange.declare_launch(&declared),
        Ok(WorkExchangeLaunchAnswer::WriteRequested { revision: 1 })
    );
    assert_eq!(
        exchange.launch_written(),
        Ok(WorkExchangeLaunchStanding::Applied)
    );
    assert_eq!(
        exchange.declare(&declared),
        Ok(Ok(WorkExchangeDeclarationVerdict::Unchanged))
    );
    let answer = exchange
        .pin_unchanged(&seats.read(), &Seats::loads_now())
        .expect("the pin answers");
    assert_eq!(answer.outcome, WorkExchangeApplyOutcome::Unchanged);
    exchange
}

#[test]
fn a_record_handed_in_reads_back_as_the_same_typed_rows() {
    let from_gateway = WorkExchangeAuthority::new(
        pair("from-partner"),
        "partner",
        WorkExchangeRowOfferers::ThePair,
        "ops",
        "kim",
        WorkExchangeRowRoute::FromGateway {
            grant: "partner-grant".to_string(),
        },
    );
    let to_gateway = WorkExchangeAuthority::new(
        pair("to-partner"),
        "sales",
        WorkExchangeRowOfferers::Members(names(&["ana", "ben"])),
        "partner",
        "desk",
        WorkExchangeRowRoute::ToGateway {
            contact: "partner-contact".to_string(),
        },
    );
    // In the order of pair id and generation, as the shell answers it.
    let record = WorkExchangeRecord::new(
        5,
        vec![
            in_force(from_gateway, 4),
            withdrawn(to_legal("lee"), 1, 3),
            in_force(to_legal("max"), 3),
            withdrawn(to_ops(), 2, 5),
            in_force(to_gateway, 5),
        ],
        vec![key("gone", 1), key("to-ops", 1)],
    );

    let mut exchange = WorkExchangeLifecycle::new();
    assert_eq!(
        exchange.record_reading(),
        WorkExchangeRecordReading::NotRead
    );
    exchange.open(true, true, 4).expect("the run opens");
    assert_eq!(
        exchange.adopt_record(&WorkExchangeRecordRead::Document(record.clone())),
        Ok(Ok(WorkExchangeRecordAnswer::Adopted { revision: 5 }))
    );
    assert_eq!(exchange.record_reading(), WorkExchangeRecordReading::Read);
    assert_eq!(exchange.revision(), 5);
    assert_eq!(exchange.record(), Ok(record.clone()));
    assert_eq!(exchange.record_to_write(), Ok(None));

    // Handed in again in another order, the table is the same table.
    let mut shuffled = record.clone();
    shuffled.rows.reverse();
    shuffled.settled.reverse();
    assert_eq!(
        exchange.adopt_record(&WorkExchangeRecordRead::Document(shuffled)),
        Ok(Ok(WorkExchangeRecordAnswer::Adopted { revision: 5 }))
    );
    assert_eq!(exchange.record(), Ok(record));

    // No document is a table at revision 0; a document this release does
    // not read is none, and nothing is applied over it.
    assert_eq!(
        exchange.adopt_record(&WorkExchangeRecordRead::NoDocument),
        Ok(Ok(WorkExchangeRecordAnswer::Adopted { revision: 0 }))
    );
    assert_eq!(exchange.record(), Ok(WorkExchangeRecord::default()));
    assert_eq!(
        exchange.adopt_record(&WorkExchangeRecordRead::Unreadable),
        Ok(Ok(WorkExchangeRecordAnswer::HeldUnreadable))
    );
    assert_eq!(
        exchange.record_reading(),
        WorkExchangeRecordReading::Unreadable
    );
    assert_eq!(exchange.record(), Ok(WorkExchangeRecord::default()));
    assert_eq!(
        exchange.declare(&declaration(1, vec![to_ops()])),
        Ok(Err(WorkExchangeLifecycleRefusal::Unreadable))
    );
}

#[test]
fn a_launch_writes_the_record_the_machine_then_holds() {
    let mut exchange = run_over(WorkExchangeRecordRead::NoDocument);
    assert_eq!(
        exchange.launch_standing(),
        WorkExchangeLaunchStanding::Absent
    );
    assert_eq!(exchange.launch_revision(), None);
    assert_eq!(
        exchange.table_declared(),
        Ok(Ok(WorkExchangeTableAnswer::NotDeclared))
    );
    assert_eq!(exchange.launch_declaration_stands(), Ok(Ok(false)));

    let declared = declaration(1, vec![to_legal("lee"), to_ops()]);
    assert_eq!(
        exchange.declare_launch(&declared),
        Ok(WorkExchangeLaunchAnswer::WriteRequested { revision: 1 })
    );
    let to_write = WorkExchangeRecord::new(
        1,
        vec![in_force(to_legal("lee"), 1), in_force(to_ops(), 1)],
        vec![],
    );
    assert_eq!(exchange.record_to_write(), Ok(Some(to_write.clone())));
    assert_eq!(
        exchange.record(),
        Ok(WorkExchangeRecord::default()),
        "nothing is in force before the write is known to have written"
    );
    assert_eq!(
        exchange.row_standing(&key("to-ops", 1)),
        Ok(Ok(WorkExchangeRowAnswer::NotInForce))
    );

    assert_eq!(
        exchange.launch_written(),
        Ok(WorkExchangeLaunchStanding::Applied)
    );
    assert_eq!(exchange.record(), Ok(to_write));
    assert_eq!(exchange.record_to_write(), Ok(None));
    assert_eq!(
        exchange.launch_standing(),
        WorkExchangeLaunchStanding::Applied
    );
    assert_eq!(exchange.launch_revision(), Some(1));
    assert_eq!(
        exchange.table_declared(),
        Ok(Ok(WorkExchangeTableAnswer::Declared { revision: 1 }))
    );
    assert_eq!(exchange.launch_declaration_stands(), Ok(Ok(true)));
    assert_eq!(
        exchange.row_standing(&key("to-ops", 1)),
        Ok(Ok(WorkExchangeRowAnswer::InForce { revision: 1 }))
    );
    assert_eq!(
        exchange.row_standing(&key("to-ops", 2)),
        Ok(Ok(WorkExchangeRowAnswer::NotInForce))
    );

    // A launch whose record was not written is refused; so is one whose
    // declaration holds a row of another gateway. A refused launch answers
    // every question with its refusal.
    let mut not_recorded = run_over(WorkExchangeRecordRead::NoDocument);
    not_recorded
        .declare_launch(&declared)
        .expect("the launch's declaration");
    assert_eq!(
        not_recorded.write_not_written(),
        Ok(WorkExchangeWriteEndAnswer::LaunchRefused(
            WorkExchangeLaunchRefusal::NotRecorded
        ))
    );
    assert_eq!(
        not_recorded.table_declared(),
        Ok(Err(WorkExchangeLifecycleRefusal::NotOpen))
    );
    assert_eq!(
        not_recorded.launch_declaration_stands(),
        Ok(Err(WorkExchangeLifecycleRefusal::NotOpen))
    );
    assert_eq!(
        not_recorded.mob_loaded("ops"),
        Ok(Err(WorkExchangeLifecycleRefusal::NotOpen))
    );

    let mut not_known = run_over(WorkExchangeRecordRead::NoDocument);
    not_known
        .declare_launch(&declared)
        .expect("the launch's declaration");
    assert_eq!(
        not_known.write_outcome_not_known(),
        Ok(WorkExchangeWriteEndAnswer::LaunchRefused(
            WorkExchangeLaunchRefusal::OutcomeNotKnown
        ))
    );

    let through_a_gateway = WorkExchangeAuthority::new(
        pair("to-partner"),
        "sales",
        WorkExchangeRowOfferers::EveryMember,
        "partner",
        "desk",
        WorkExchangeRowRoute::ToGateway {
            contact: "partner-contact".to_string(),
        },
    );
    let mut another_gateway = run_over(WorkExchangeRecordRead::NoDocument);
    assert_eq!(
        another_gateway.declare_launch(&declaration(1, vec![to_ops(), through_a_gateway])),
        Ok(WorkExchangeLaunchAnswer::Refused(
            WorkExchangeLaunchRefusal::RouteNotServed
        ))
    );

    // An older declaration gets its standing and nothing is written.
    let mut older = run_over(WorkExchangeRecordRead::Document(WorkExchangeRecord::new(
        3,
        vec![in_force(to_ops(), 1)],
        vec![],
    )));
    assert_eq!(
        older.declare_launch(&declaration(2, vec![to_ops()])),
        Ok(WorkExchangeLaunchAnswer::Standing(
            WorkExchangeLaunchStanding::OlderThanApplied
        ))
    );
    assert_eq!(older.record_to_write(), Ok(None));
}

#[test]
fn an_apply_marks_writes_and_pins_the_seats_it_read() {
    let seats = Seats::new();
    let mut exchange = applied_run(&seats);
    assert_eq!(
        exchange.accepting_marks(),
        Ok(vec![
            mark("legal", "lee", seats.lee),
            mark("ops", "kim", seats.kim)
        ])
    );
    assert_eq!(
        exchange.offering_marks(),
        Ok(vec![
            mark("sales", "ana", seats.ana),
            mark("sales", "ben", seats.ben)
        ])
    );
    assert_eq!(
        exchange.offer_to("ops", "kim"),
        Ok(Ok(WorkExchangeOfferAnswer::AppliedInThisLoad(seats.kim)))
    );
    assert_eq!(
        exchange.offer_to("ops", "nat"),
        Ok(Ok(WorkExchangeOfferAnswer::NotDeclared))
    );

    // A member's own offer is admitted from exactly the seat that was
    // pinned; what the host carries needs no seat.
    let offers = |seat| WorkExchangeRowUse::Offers {
        member: "ana",
        seat,
        acceptor: "kim",
    };
    let admitted = Ok(Ok(WorkExchangeRowUseAnswer::Admitted { generation: 1 }));
    assert_eq!(
        exchange.use_of("sales", &pair("to-ops"), offers(seats.ana)),
        admitted
    );
    assert_eq!(
        exchange.use_of("sales", &pair("to-ops"), offers(seats.ben)),
        Ok(Ok(WorkExchangeRowUseAnswer::NotAdmitted))
    );
    assert_eq!(
        exchange.use_of(
            "sales",
            &pair("to-ops"),
            WorkExchangeRowUse::CarriedBack {
                member: "ana",
                acceptor: "kim"
            }
        ),
        admitted
    );
    assert_eq!(
        exchange.use_of(
            "ops",
            &pair("to-ops"),
            WorkExchangeRowUse::CarriedIn { offerer: "ana" }
        ),
        admitted
    );
    assert_eq!(
        exchange.use_of(
            "ops",
            &pair("to-ops"),
            WorkExchangeRowUse::Holds {
                member: "kim",
                offerer: "ana"
            }
        ),
        admitted
    );
    assert_eq!(
        exchange.use_of(
            "ops",
            &pair("never-declared"),
            WorkExchangeRowUse::CarriedIn { offerer: "ana" }
        ),
        Ok(Ok(WorkExchangeRowUseAnswer::NotAdmitted))
    );

    // An apply at run time: asked before the record is read, the record
    // read again, the declaration judged a step.
    let step = declaration(2, vec![to_ops(), to_legal("max")]);
    assert_eq!(exchange.apply_may_begin(authorities(&step)), Ok(Ok(())));
    let read = exchange.record().expect("the table");
    exchange
        .adopt_record(&WorkExchangeRecordRead::Document(read))
        .expect("a read")
        .expect("no refusal");
    assert_eq!(
        exchange.declare(&step),
        Ok(Ok(WorkExchangeDeclarationVerdict::Step))
    );
    let to_write = WorkExchangeRecord::new(
        2,
        vec![
            withdrawn(to_legal("lee"), 1, 2),
            in_force(to_legal("max"), 2),
            in_force(to_ops(), 1),
        ],
        vec![],
    );
    // Before the mark nothing is to be written, and the record the
    // declaration would leave can be read.
    assert_eq!(exchange.record_to_write(), Ok(None));
    assert_eq!(
        exchange.record_after_the_declaration(),
        Ok(Some(to_write.clone()))
    );
    assert_eq!(exchange.mark_apply(), Ok(2));

    assert_eq!(exchange.record_to_write(), Ok(Some(to_write.clone())));
    assert_eq!(
        exchange.record_after_the_declaration(),
        Ok(Some(to_write.clone()))
    );
    // One row by its key: the table's rows only, not the row the
    // declaration would put in force.
    assert_eq!(
        exchange.row(&key("to-legal", 1)),
        Ok(Some(in_force(to_legal("lee"), 1)))
    );
    assert_eq!(exchange.row(&key("to-legal", 2)), Ok(None));
    assert_eq!(exchange.marked_rows(), Ok(vec![key("to-legal", 1)]));
    assert_eq!(
        exchange.newly_named(),
        Ok(vec![WorkExchangeMember::new("legal", "max")])
    );
    assert_eq!(
        exchange.row_standing(&key("to-legal", 1)),
        Ok(Ok(WorkExchangeRowAnswer::Pending))
    );
    assert_eq!(
        exchange.offer_to("legal", "lee"),
        Ok(Ok(WorkExchangeOfferAnswer::NotKnown))
    );
    assert_eq!(exchange.revision(), 1);

    // Written: the table is what was written, and every mark is replaced.
    let max = WorkMemberSeat::new(MobIncarnationId::mint(), 1);
    let mut read_seats = seats.read();
    read_seats.accepting.push(mark("legal", "max", max));
    let answer = exchange
        .apply_written(&read_seats, &Seats::loads_now())
        .expect("the apply answers");
    assert_eq!(answer.outcome, WorkExchangeApplyOutcome::Applied);
    assert_eq!(
        answer.accepting,
        vec![
            mark("legal", "lee", seats.lee),
            mark("legal", "max", max),
            mark("ops", "kim", seats.kim)
        ]
    );
    assert_eq!(
        answer.offering,
        vec![
            mark("sales", "ana", seats.ana),
            mark("sales", "ben", seats.ben)
        ]
    );
    assert_eq!(exchange.accepting_marks(), Ok(answer.accepting));
    assert_eq!(exchange.record(), Ok(to_write));
    assert_eq!(exchange.record_to_write(), Ok(None));
    assert_eq!(exchange.record_after_the_declaration(), Ok(None));
    assert_eq!(exchange.marked_rows(), Ok(vec![]));
    assert_eq!(exchange.newly_named(), Ok(vec![]));
    assert_eq!(
        exchange.row(&key("to-legal", 1)),
        Ok(Some(withdrawn(to_legal("lee"), 1, 2)))
    );
    assert_eq!(
        exchange.row(&key("to-legal", 2)),
        Ok(Some(in_force(to_legal("max"), 2)))
    );
    assert_eq!(exchange.row(&key("to-legal", 3)), Ok(None));
    assert_eq!(
        exchange.offer_to("legal", "max"),
        Ok(Ok(WorkExchangeOfferAnswer::AppliedInThisLoad(max)))
    );
    // The withdrawn row names nobody for a new offer, though the mark of
    // its acceptor stands.
    assert_eq!(
        exchange.offer_to("legal", "lee"),
        Ok(Ok(WorkExchangeOfferAnswer::NotDeclared))
    );
    assert_eq!(
        exchange.row_standing(&key("to-legal", 2)),
        Ok(Ok(WorkExchangeRowAnswer::InForce { revision: 2 }))
    );
    // The apply put another revision in the place of the launch's: the
    // launch's declaration no longer stands as the applied one, and the
    // run declared the table by its apply.
    assert_eq!(exchange.launch_declaration_stands(), Ok(Ok(false)));
    assert_eq!(
        exchange.table_declared(),
        Ok(Ok(WorkExchangeTableAnswer::Declared { revision: 2 }))
    );

    // A load of a mob forgets the marks of its members, and of no other.
    assert_eq!(exchange.mob_load_began("legal"), Ok(Ok(())));
    assert_eq!(
        exchange.accepting_marks(),
        Ok(vec![mark("ops", "kim", seats.kim)])
    );
    assert_eq!(exchange.mob_loaded("sales"), Ok(Ok(())));
    assert_eq!(exchange.offering_marks(), Ok(vec![]));
    assert_eq!(
        exchange.offer_to("legal", "max"),
        Ok(Ok(WorkExchangeOfferAnswer::NotApplied))
    );
}

#[test]
fn a_write_that_did_not_answer_written_is_answered_its_end() {
    let seats = Seats::new();
    let step = declaration(2, vec![to_ops(), to_legal("max")]);

    // Known not to have written: the table and the marks are as before.
    let mut exchange = applied_run(&seats);
    let before = exchange.record().expect("the table");
    exchange
        .declare(&step)
        .expect("judged")
        .expect("no refusal");
    exchange.mark_apply().expect("the mark");
    assert_eq!(
        exchange.write_not_written(),
        Ok(WorkExchangeWriteEndAnswer::Apply(
            WorkExchangeWriteEnd::NotWritten
        ))
    );
    assert_eq!(exchange.record(), Ok(before.clone()));
    assert_eq!(exchange.marked_rows(), Ok(vec![]));
    assert_eq!(exchange.record_to_write(), Ok(None));

    // No known outcome: the marked row stands until the record is read
    // again, and no declaration begins before that.
    exchange
        .declare(&step)
        .expect("judged")
        .expect("no refusal");
    exchange.mark_apply().expect("the mark");
    assert_eq!(
        exchange.write_outcome_not_known(),
        Ok(WorkExchangeWriteEndAnswer::Apply(
            WorkExchangeWriteEnd::OutcomeNotKnown
        ))
    );
    assert_eq!(exchange.marked_rows(), Ok(vec![key("to-legal", 1)]));
    assert_eq!(exchange.record_to_write(), Ok(None));
    // The machine stands unresolved: the owner reads the record and
    // applies again, and until then the member the lost write newly names
    // is not known.
    assert!(exchange.stands_unresolved());
    assert_eq!(
        exchange.offer_to("legal", "max"),
        Ok(Ok(WorkExchangeOfferAnswer::NotKnown))
    );
    assert_eq!(
        exchange.declare(&step),
        Err(WorkExchangeFault::Invalid(
            WorkExchangeLifecycleInvalid::OutOfOrder
        ))
    );
    assert_eq!(exchange.apply_may_begin(authorities(&step)), Ok(Ok(())));
    assert_eq!(
        exchange.adopt_record(&WorkExchangeRecordRead::Document(before.clone())),
        Ok(Ok(WorkExchangeRecordAnswer::Adopted { revision: 1 }))
    );
    assert_eq!(exchange.marked_rows(), Ok(vec![]));
    assert_eq!(exchange.record(), Ok(before));
    assert!(!exchange.stands_unresolved());
}

#[test]
fn a_pair_keeps_one_settled_entry_and_the_sever_is_asked_at_or_below_it() {
    // `to-legal` was settled up to generation 2; its generation 3 is
    // withdrawn in the table.
    let record = WorkExchangeRecord::new(
        4,
        vec![withdrawn(to_legal("lee"), 3, 4), in_force(to_ops(), 1)],
        vec![key("to-legal", 2)],
    );
    let mut exchange = run_over(WorkExchangeRecordRead::Document(record));
    for (generation, may) in [(1, true), (2, true), (3, true), (4, false)] {
        assert_eq!(
            exchange.sever_may_be_asked(&key("to-legal", generation)),
            Ok(Ok(may)),
            "generation {generation}"
        );
    }
    assert_eq!(
        exchange.sever_may_be_asked(&key("to-ops", 1)),
        Ok(Ok(false))
    );

    // The settle of generation 3 writes ONE entry for the pair, raised.
    exchange
        .settle_withdrawn(
            &key("to-legal", 3),
            WorkExchangeGraphReading::Clear,
            WorkExchangeGraphReading::Clear,
        )
        .expect("the settle")
        .expect("no refusal");
    let to_write =
        WorkExchangeRecord::new(4, vec![in_force(to_ops(), 1)], vec![key("to-legal", 3)]);
    assert_eq!(exchange.record_to_write(), Ok(Some(to_write.clone())));
    assert_eq!(exchange.settle_written(), Ok(()));
    assert_eq!(exchange.record(), Ok(to_write.clone()));
    // The record it wrote is a table it reads.
    assert_eq!(
        exchange.adopt_record(&WorkExchangeRecordRead::Document(to_write)),
        Ok(Ok(WorkExchangeRecordAnswer::Adopted { revision: 4 }))
    );
    assert_eq!(
        exchange.sever_may_be_asked(&key("to-legal", 3)),
        Ok(Ok(true))
    );

    // A document with two entries for one pair id is no table.
    let twice = WorkExchangeRecord::new(
        4,
        vec![in_force(to_ops(), 1)],
        vec![key("to-legal", 2), key("to-legal", 3)],
    );
    assert_eq!(
        exchange.adopt_record(&WorkExchangeRecordRead::Document(twice)),
        Ok(Ok(WorkExchangeRecordAnswer::HeldUnreadable))
    );
    assert_eq!(
        exchange.sever_may_be_asked(&key("to-legal", 2)),
        Ok(Ok(false))
    );

    // A settle BELOW its pair's entry leaves the entry, and the record the
    // shell asks to be written is the record the machine then holds: the
    // rule "raise, never lower" is one rule in both.
    let below = WorkExchangeRecord::new(
        4,
        vec![withdrawn(to_legal("lee"), 1, 2), in_force(to_ops(), 1)],
        vec![key("to-legal", 3)],
    );
    let mut exchange = run_over(WorkExchangeRecordRead::Document(below));
    exchange
        .settle_withdrawn(
            &key("to-legal", 1),
            WorkExchangeGraphReading::Clear,
            WorkExchangeGraphReading::Clear,
        )
        .expect("the settle")
        .expect("no refusal");
    let to_write =
        WorkExchangeRecord::new(4, vec![in_force(to_ops(), 1)], vec![key("to-legal", 3)]);
    assert_eq!(exchange.record_to_write(), Ok(Some(to_write.clone())));
    assert_eq!(exchange.settle_written(), Ok(()));
    assert_eq!(exchange.record(), Ok(to_write));
}

#[test]
fn a_refusal_is_an_answer_and_a_fault_is_not() {
    let seats = Seats::new();
    let through_a_gateway = WorkExchangeAuthority::new(
        pair("to-partner"),
        "sales",
        WorkExchangeRowOfferers::EveryMember,
        "partner",
        "desk",
        WorkExchangeRowRoute::ToGateway {
            contact: "partner-contact".to_string(),
        },
    );

    // A run that is not opened refuses a question; an input out of its
    // order is a fault.
    let mut closed = WorkExchangeLifecycle::new();
    assert_eq!(
        closed.row_standing(&key("to-ops", 1)),
        Ok(Err(WorkExchangeLifecycleRefusal::NotOpen))
    );
    assert_eq!(
        closed.settle_may_begin(),
        Ok(Err(WorkExchangeLifecycleRefusal::NotOpen))
    );
    assert_eq!(
        closed.mark_apply(),
        Err(WorkExchangeFault::Invalid(
            WorkExchangeLifecycleInvalid::OutOfOrder
        ))
    );
    closed.open(true, true, 2).expect("the run opens");
    assert_eq!(
        closed.open(true, true, 2),
        Err(WorkExchangeFault::Invalid(
            WorkExchangeLifecycleInvalid::AlreadyOpened
        ))
    );
    assert_eq!(
        closed.declare(&declaration(1, vec![to_ops()])),
        Err(WorkExchangeFault::Invalid(
            WorkExchangeLifecycleInvalid::RecordNotRead
        ))
    );

    // A declaration holds one row for a pair id.
    assert_eq!(
        WorkExchangeDeclaration::new(
            1,
            [
                WorkExchangeDeclaredRow::new(to_legal("lee"), true),
                WorkExchangeDeclaredRow::new(to_legal("max"), true),
            ],
        ),
        Err(WorkExchangeFault::Invalid(
            WorkExchangeLifecycleInvalid::PairDeclaredTwice
        ))
    );

    let mut exchange = applied_run(&seats);
    let before = exchange.record().expect("the table");
    let with_a_gateway = declaration(2, vec![to_ops(), through_a_gateway]);
    assert!(with_a_gateway.another_gateways_row());
    assert_eq!(
        exchange.apply_may_begin(authorities(&with_a_gateway)),
        Ok(Err(WorkExchangeLifecycleRefusal::RouteNotServed))
    );
    assert_eq!(
        exchange.declare(&with_a_gateway),
        Ok(Err(WorkExchangeLifecycleRefusal::RouteNotServed))
    );
    assert_eq!(
        exchange.declare(&declaration(1, vec![to_ops()])),
        Ok(Ok(WorkExchangeDeclarationVerdict::Conflict))
    );
    // A conflict is neither pinned nor marked; it is given up, and the
    // table is as before.
    assert_eq!(
        exchange.pin_unchanged(&seats.read(), &Seats::loads_now()),
        Err(WorkExchangeFault::Invalid(
            WorkExchangeLifecycleInvalid::NotUnchanged
        ))
    );
    assert_eq!(
        exchange.mark_apply(),
        Err(WorkExchangeFault::Invalid(
            WorkExchangeLifecycleInvalid::NotAStep
        ))
    );
    assert_eq!(exchange.abandon_declaration(), Ok(()));
    assert_eq!(exchange.record(), Ok(before));
    assert_eq!(
        exchange.abandon_declaration(),
        Err(WorkExchangeFault::Invalid(
            WorkExchangeLifecycleInvalid::OutOfOrder
        ))
    );

    // A lower revision is a rollback. A row whose content changed is a
    // step that marks the row.
    let mut later = run_over(WorkExchangeRecordRead::Document(WorkExchangeRecord::new(
        3,
        vec![in_force(to_ops(), 1)],
        vec![],
    )));
    assert_eq!(
        later.declare(&declaration(2, vec![to_ops()])),
        Ok(Err(WorkExchangeLifecycleRefusal::Rollback))
    );
    let other_content =
        WorkExchangeDeclaration::new(4, [WorkExchangeDeclaredRow::new(to_ops(), false)])
            .expect("one row");
    assert_eq!(
        later.declare(&other_content),
        Ok(Ok(WorkExchangeDeclarationVerdict::Step))
    );
    assert_eq!(later.mark_apply(), Ok(4));
    assert_eq!(later.marked_rows(), Ok(vec![key("to-ops", 1)]));
    assert_eq!(
        later.record_to_write(),
        Ok(Some(WorkExchangeRecord::new(
            4,
            vec![in_force(to_ops(), 1)],
            vec![]
        )))
    );
}

#[test]
fn a_settle_writes_the_record_without_the_row() {
    let record = WorkExchangeRecord::new(
        2,
        vec![withdrawn(to_legal("lee"), 1, 2), in_force(to_ops(), 1)],
        vec![key("gone", 1)],
    );
    let mut exchange = run_over(WorkExchangeRecordRead::Document(record.clone()));
    assert_eq!(exchange.settle_may_begin(), Ok(Ok(())));
    assert_eq!(
        exchange.sever_may_be_asked(&key("to-legal", 1)),
        Ok(Ok(true))
    );
    assert_eq!(exchange.sever_may_be_asked(&key("gone", 1)), Ok(Ok(true)));
    assert_eq!(
        exchange.sever_may_be_asked(&key("to-ops", 1)),
        Ok(Ok(false))
    );

    assert_eq!(
        exchange.settle_withdrawn(
            &key("to-ops", 1),
            WorkExchangeGraphReading::Clear,
            WorkExchangeGraphReading::Clear
        ),
        Ok(Err(WorkExchangeLifecycleRefusal::NoSuchWithdrawnRow))
    );
    assert_eq!(
        exchange.settle_withdrawn(
            &key("to-legal", 1),
            WorkExchangeGraphReading::Clear,
            WorkExchangeGraphReading::HoldsOpen
        ),
        Ok(Err(WorkExchangeLifecycleRefusal::HoldsOpenHalf))
    );
    assert_eq!(exchange.record_to_write(), Ok(None));

    assert_eq!(
        exchange.settle_withdrawn(
            &key("to-legal", 1),
            WorkExchangeGraphReading::Clear,
            WorkExchangeGraphReading::GoneWithItsMob
        ),
        Ok(Ok(()))
    );
    let to_write = WorkExchangeRecord::new(
        2,
        vec![in_force(to_ops(), 1)],
        vec![key("gone", 1), key("to-legal", 1)],
    );
    assert_eq!(exchange.record_to_write(), Ok(Some(to_write.clone())));

    // Not settled: the record stands as read.
    assert_eq!(
        exchange.settle_not_settled(WorkExchangeWriteEnd::NotWritten),
        Ok(WorkExchangeWriteEnd::NotWritten)
    );
    assert_eq!(exchange.record(), Ok(record));
    assert_eq!(exchange.record_to_write(), Ok(None));

    // Settled: the table is what was written.
    exchange
        .settle_withdrawn(
            &key("to-legal", 1),
            WorkExchangeGraphReading::Clear,
            WorkExchangeGraphReading::Clear,
        )
        .expect("the settle")
        .expect("no refusal");
    assert_eq!(exchange.settle_written(), Ok(()));
    assert_eq!(exchange.record(), Ok(to_write));
    assert_eq!(
        exchange.sever_may_be_asked(&key("to-legal", 1)),
        Ok(Ok(true))
    );
    assert_eq!(
        exchange.settle_written(),
        Err(WorkExchangeFault::Invalid(
            WorkExchangeLifecycleInvalid::OutOfOrder
        ))
    );
}

#[test]
fn a_seat_whose_mob_was_loaded_again_or_has_no_load_number_is_not_pinned() {
    let seats = Seats::new();
    let mut exchange = applied_run(&seats);
    let declared = declaration(1, vec![to_ops(), to_legal("lee")]);

    // `legal` was loaded again between the read and the pin; `sales` has no
    // number at the pin.
    assert_eq!(
        exchange.declare(&declared),
        Ok(Ok(WorkExchangeDeclarationVerdict::Unchanged))
    );
    let answer = exchange
        .pin_unchanged(&seats.read(), &loads(&[("ops", 1), ("legal", 2)]))
        .expect("the pin answers");
    assert_eq!(answer.accepting, vec![mark("ops", "kim", seats.kim)]);
    assert!(answer.offering.is_empty(), "{:?}", answer.offering);
    assert_eq!(
        exchange.offer_to("legal", "lee"),
        Ok(Ok(WorkExchangeOfferAnswer::NotApplied))
    );
    assert_eq!(
        exchange.use_of(
            "sales",
            &pair("to-ops"),
            WorkExchangeRowUse::Offers {
                member: "ana",
                seat: seats.ana,
                acceptor: "kim"
            }
        ),
        Ok(Ok(WorkExchangeRowUseAnswer::NotAdmitted))
    );
}

#[test]
fn a_restored_exchange_admits_at_its_limit_and_can_still_remove_above_it() {
    const LIMIT: u64 = 256;
    // Restore the same table a previous run could have written: the original
    // pairs were removed at revision 2, which also installed to-ops. No
    // replay of unrelated intermediate declarations is needed for this read.
    let mut rows: Vec<_> = (1..LIMIT)
        .map(|n| {
            let mut old = to_ops();
            old.pair = pair(&format!("retired-{n:03}"));
            withdrawn(old, 1, 2)
        })
        .collect();
    rows.push(in_force(to_ops(), 2));
    let mut exchange = WorkExchangeLifecycle::new();
    exchange.open(true, true, LIMIT).expect("open");
    assert_eq!(
        exchange.adopt_record(&WorkExchangeRecordRead::Document(WorkExchangeRecord::new(
            2,
            rows,
            vec![],
        ))),
        Ok(Ok(WorkExchangeRecordAnswer::Adopted { revision: 2 }))
    );

    let commit = |exchange: &mut WorkExchangeLifecycle, revision| {
        assert_eq!(exchange.mark_apply(), Ok(revision));
        let written = exchange
            .record_to_write()
            .expect("read the mark")
            .expect("record");
        let answer = exchange
            .apply_written(&WorkExchangeSeatsRead::default(), &BTreeMap::new())
            .expect("commit");
        assert_eq!(answer.outcome, WorkExchangeApplyOutcome::Applied);
        assert_eq!(exchange.record().expect("committed record"), written);
        written
    };
    let count_withdrawn = |record: &WorkExchangeRecord| {
        record
            .rows
            .iter()
            .filter(|row| matches!(row.standing, WorkExchangeTableStanding::Withdrawn { .. }))
            .count()
    };

    // Replacing to-ops leaves exactly the limit of withdrawn rows.
    assert_eq!(
        exchange.declare(&declaration(3, vec![to_legal("lee")])),
        Ok(Ok(WorkExchangeDeclarationVerdict::Step))
    );
    let at_limit = commit(&mut exchange, 3);
    assert_eq!(count_withdrawn(&at_limit), 256);
    assert_eq!(
        exchange.row(&key("to-legal", 3)),
        Ok(Some(in_force(to_legal("lee"), 3)))
    );

    // Replacing the one remaining row would leave 257. Refusal does not
    // write or consume the proposed revision.
    assert_eq!(
        exchange.declare(&declaration(4, vec![to_ops()])),
        Ok(Ok(WorkExchangeDeclarationVerdict::TooManyWithdrawn))
    );
    let proposed = exchange
        .record_after_the_declaration()
        .expect("read")
        .expect("proposal");
    assert_eq!(count_withdrawn(&proposed), 257);
    assert_eq!(exchange.record_to_write(), Ok(None));
    assert_eq!(
        exchange.mark_apply(),
        Err(WorkExchangeFault::Invalid(
            WorkExchangeLifecycleInvalid::NotAStep
        ))
    );
    assert_eq!(exchange.record_to_write(), Ok(None));
    exchange.abandon_declaration().expect("abandon refusal");
    assert_eq!(exchange.record(), Ok(at_limit));

    // The same live state and revision can remove that row. No row remains
    // in force, and the record really committed all 257 withdrawals.
    assert_eq!(
        exchange.declare(&declaration(4, vec![])),
        Ok(Ok(WorkExchangeDeclarationVerdict::Step))
    );
    let removed = commit(&mut exchange, 4);
    assert_eq!(removed.revision, 4);
    assert_eq!(removed.rows.len(), 257);
    assert_eq!(count_withdrawn(&removed), 257);
}

#[test]
fn a_declaration_under_way_is_read_as_the_record_it_would_leave() {
    // Two withdrawn rows stand, and the run takes no new row over more
    // than two.
    let record = WorkExchangeRecord::new(
        3,
        vec![
            withdrawn(to_legal("lee"), 1, 2),
            withdrawn(to_legal("max"), 2, 3),
            in_force(to_ops(), 1),
        ],
        vec![],
    );
    let mut exchange = run_over(WorkExchangeRecordRead::Document(record.clone()));
    assert_eq!(exchange.record_after_the_declaration(), Ok(None));

    // A declaration that drops `to-ops` and puts `to-legal` in force again
    // would leave three withdrawn rows.
    assert_eq!(
        exchange.declare(&declaration(4, vec![to_legal("ann")])),
        Ok(Ok(WorkExchangeDeclarationVerdict::TooManyWithdrawn))
    );
    let would_leave = exchange
        .record_after_the_declaration()
        .expect("the view")
        .expect("a declaration of a higher revision is under way");
    assert_eq!(
        would_leave,
        WorkExchangeRecord::new(
            4,
            vec![
                withdrawn(to_legal("lee"), 1, 2),
                withdrawn(to_legal("max"), 2, 3),
                in_force(to_legal("ann"), 4),
                withdrawn(to_ops(), 1, 4),
            ],
            vec![],
        )
    );
    let withdrawn_rows = would_leave
        .rows
        .iter()
        .filter(|row| matches!(row.standing, WorkExchangeTableStanding::Withdrawn { .. }))
        .count();
    assert_eq!(withdrawn_rows, 3);
    // Nothing is written and the table is as read.
    assert_eq!(exchange.record_to_write(), Ok(None));
    assert_eq!(exchange.record(), Ok(record.clone()));
    assert_eq!(exchange.row(&key("to-legal", 4)), Ok(None));
    assert_eq!(
        exchange.row(&key("to-ops", 1)),
        Ok(Some(in_force(to_ops(), 1)))
    );

    // Given up, no declaration is under way.
    assert_eq!(exchange.abandon_declaration(), Ok(()));
    assert_eq!(exchange.record_after_the_declaration(), Ok(None));
    assert_eq!(exchange.record(), Ok(record));

    // A declaration at the applied revision writes nothing: there is no
    // record it would leave.
    assert_eq!(
        exchange.declare(&declaration(3, vec![to_ops()])),
        Ok(Ok(WorkExchangeDeclarationVerdict::Unchanged))
    );
    assert_eq!(exchange.record_after_the_declaration(), Ok(None));
    assert_eq!(exchange.abandon_declaration(), Ok(()));
}
