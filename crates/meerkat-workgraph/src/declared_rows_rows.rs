//! Rows of the declared rows lifecycle's typed shell.
//!
//! The decisions are the machine's and have their own rows beside the
//! machine. These rows drive the shell the way the owner of a host's record
//! does (the run, the record's read, a declaration, a withdrawal, a release
//! with a mob, the ends of a write) and check what the shell itself does:
//! that a typed row handed in reads back as the same typed row, that the
//! record it says to write is the record the machine then holds, that the
//! image it answers is made of the rows the machine named, and that a
//! refusal and a fault are told apart.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use meerkat_core::service::MobIncarnationId;

use crate::declared_rows::{
    WORK_DECLARED_GRANT_NAME_MAX_BYTES, WorkDeclaration, WorkDeclaredContent,
    WorkDeclaredDeclareAnswer, WorkDeclaredGrant, WorkDeclaredImage, WorkDeclaredLeftOut,
    WorkDeclaredMobStanding, WorkDeclaredOwedRelease, WorkDeclaredRecord, WorkDeclaredRecordAnswer,
    WorkDeclaredRecordRead, WorkDeclaredReleaseAnswer, WorkDeclaredRow, WorkDeclaredRows,
    WorkDeclaredRowsFault, WorkDeclaredRowsInvalid, WorkDeclaredRowsRefusal, WorkDeclaredSlot,
    WorkDeclaredSpeaking, WorkDeclaredSuccession, WorkDeclaredSuccessionBasis,
    WorkDeclaredUseAnswer, WorkDeclaredWithdrawAnswer, WorkDeclaredWrite,
    WorkDeclaredWriteEndAnswer, WorkDeclaredWriteOutcome,
};
use crate::order::{WorkMemberSeat, WorkOrderParty, WorkSeatEndFact};

/// What a declaration that rests on no seat's end is handed for the earlier
/// seat: the fact is not read for it.
const NO_BASIS: WorkSeatEndFact = WorkSeatEndFact::CannotTell;
use crate::register::{WorkDecisionScope, WorkDecisionTopic, WorkGrantRef, WorkRegisterSeatAnswer};
use crate::types::{WorkItemId, WorkOwnerKey};

fn member(mob: &str, name: &str) -> WorkOwnerKey {
    WorkOwnerKey::mob_agent(mob, name).expect("a mob member's key")
}

fn party(mob: &str, name: &str, seat: WorkMemberSeat) -> WorkOrderParty {
    WorkOrderParty::mob_member(member(mob, name), seat).expect("a seated mob member")
}

fn work(id: &str) -> WorkItemId {
    WorkItemId::new(id).expect("a work item id")
}

fn grant_name(name: &str) -> WorkGrantRef {
    WorkGrantRef::new(name).expect("a grant name")
}

fn scope(topics: &[&str]) -> WorkDecisionScope {
    WorkDecisionScope::new(
        topics
            .iter()
            .map(|topic| WorkDecisionTopic::new(*topic).expect("a topic")),
    )
    .expect("a scope")
}

/// The host declares: `kim` of `ops` decides about pricing for `w1`.
fn pricing() -> WorkDeclaration {
    WorkDeclaration::grant(
        grant_name("pricing"),
        member("ops", "kim"),
        work("w1"),
        scope(&["pricing"]),
    )
    .expect("a grant")
}

/// The same grant as a row of the record, held by `kim` in `seat`.
fn pricing_row(seat: WorkMemberSeat, generation: u64) -> WorkDeclaredRow {
    WorkDeclaredRow::new(
        WorkDeclaredContent::Grant(
            WorkDeclaredGrant::new(
                grant_name("pricing"),
                party("ops", "kim", seat),
                work("w1"),
                scope(&["pricing"]),
            )
            .expect("a grant row"),
        ),
        generation,
    )
}

/// A grant of another name or mob, as a row of the record.
fn grant_row(
    mob: &str,
    name: &str,
    holder: &str,
    seat: WorkMemberSeat,
    generation: u64,
) -> WorkDeclaredRow {
    WorkDeclaredRow::new(
        WorkDeclaredContent::Grant(
            WorkDeclaredGrant::new(
                grant_name(name),
                party(mob, holder, seat),
                work("w1"),
                scope(&["quotes"]),
            )
            .expect("a grant row"),
        ),
        generation,
    )
}

/// The host records: `lee` of `ops` succeeds `earlier` on `w1`.
fn handover(earlier: &WorkOrderParty) -> WorkDeclaration {
    WorkDeclaration::succession(
        work("w1"),
        earlier.clone(),
        member("ops", "lee"),
        WorkDeclaredSuccessionBasis::WorkMoved,
    )
    .expect("a succession")
}

/// The same succession as a row of the record, with `lee` in `seat`.
fn handover_row(
    earlier: &WorkOrderParty,
    seat: WorkMemberSeat,
    generation: u64,
) -> WorkDeclaredRow {
    WorkDeclaredRow::new(
        WorkDeclaredContent::Succession(
            WorkDeclaredSuccession::new(
                work("w1"),
                earlier.clone(),
                party("ops", "lee", seat),
                WorkDeclaredSuccessionBasis::WorkMoved,
            )
            .expect("a succession row"),
        ),
        generation,
    )
}

/// A run that speaks, whose records keep the document, over `record`.
fn run_over(record: WorkDeclaredRecordRead) -> (WorkDeclaredRows, WorkDeclaredRecordAnswer) {
    let mut rows = WorkDeclaredRows::new();
    rows.open(true, 8).expect("the run opens");
    let answer = rows
        .adopt_record(&record, WorkDeclaredSpeaking::Speaks)
        .expect("the record is handed in");
    (rows, answer)
}

fn document(revision: u64, rows: Vec<WorkDeclaredRow>) -> WorkDeclaredRecordRead {
    WorkDeclaredRecordRead::Document(WorkDeclaredRecord::new(revision, rows))
}

/// The rows of a stated image.
fn rows_of(image: &WorkDeclaredImage) -> Vec<WorkDeclaredRow> {
    image.rows().expect("an image is stated").to_vec()
}

/// `image` is stated and holds exactly `expected`, in whatever order.
fn assert_image(image: &WorkDeclaredImage, expected: &[&WorkDeclaredRow]) {
    let rows = rows_of(image);
    assert_eq!(rows.len(), expected.len(), "the image holds {rows:?}");
    for row in expected {
        assert!(rows.contains(row), "the image holds {row:?}: {rows:?}");
    }
}

fn write_of_declare(answer: WorkDeclaredDeclareAnswer) -> WorkDeclaredWrite {
    match answer {
        WorkDeclaredDeclareAnswer::WriteRequested(write) => write,
        other => panic!("a write is asked for, got {other:?}"),
    }
}

fn write_of_withdraw(answer: WorkDeclaredWithdrawAnswer) -> WorkDeclaredWrite {
    match answer {
        WorkDeclaredWithdrawAnswer::WriteRequested(write) => write,
        other => panic!("a write is asked for, got {other:?}"),
    }
}

fn write_of_release(answer: WorkDeclaredReleaseAnswer) -> WorkDeclaredWrite {
    match answer {
        WorkDeclaredReleaseAnswer::WriteRequested(write) => write,
        other => panic!("a write is asked for, got {other:?}"),
    }
}

#[test]
fn a_declaration_is_written_and_reads_back_as_the_same_typed_row() {
    let kim = WorkMemberSeat::new(MobIncarnationId::mint(), 1);
    let (mut rows, answer) = run_over(WorkDeclaredRecordRead::NoDocument);
    match &answer {
        WorkDeclaredRecordAnswer::Adopted { revision: 0, image } => assert_image(image, &[]),
        other => panic!("a record with no document is a record of no row: {other:?}"),
    }

    // The declaration asks for a write of the record with the row in it.
    // The row is pinned to the seat that was read and has the next revision
    // as its generation; it is in no image while the write is under way.
    let write = write_of_declare(
        rows.declare(
            &pricing(),
            WorkRegisterSeatAnswer::Seated(kim),
            false,
            NO_BASIS,
        )
        .expect("no fault")
        .expect("no refusal"),
    );
    let made = write.made.clone().expect("the declaration makes a row");
    assert_eq!(made, pricing_row(kim, 1));
    assert_eq!(made.content.mob(), "ops");
    assert_eq!(made.content.seat(), kim);
    assert_eq!(write.record, WorkDeclaredRecord::new(1, vec![made.clone()]));
    assert!(write.taken_out.is_empty());
    assert_image(&write.image, &[]);
    assert_eq!(
        rows.record().expect("no fault"),
        None,
        "a write is under way"
    );

    // The reference the register records for the grant is its name at its
    // generation.
    let WorkDeclaredContent::Grant(grant) = &made.content else {
        panic!("a grant was declared");
    };
    assert_eq!(
        grant.reference_at(made.generation).expect("a reference"),
        grant_name("pricing@1")
    );

    // Known to have written: the record the machine holds is the record it
    // said to write, and the row is in the image.
    let landed = rows
        .write_ended(WorkDeclaredWriteOutcome::Written)
        .expect("no fault");
    match &landed {
        WorkDeclaredWriteEndAnswer::Landed { revision: 1, image } => {
            assert_image(image, &[&made]);
        }
        other => panic!("the write landed: {other:?}"),
    }
    assert_eq!(rows.record().expect("no fault"), Some(write.record.clone()));
    assert_eq!(
        rows.row_in(&pricing().slot()).expect("no fault"),
        Some(made.clone())
    );
    assert_eq!(
        made.content.slot().expect("a slot"),
        WorkDeclaredSlot::grant("ops", grant_name("pricing"))
    );

    // The same declaration again is unchanged, and answers the same row.
    assert_eq!(
        rows.declare(
            &pricing(),
            WorkRegisterSeatAnswer::Seated(kim),
            false,
            NO_BASIS,
        )
        .expect("no fault")
        .expect("no refusal"),
        WorkDeclaredDeclareAnswer::Unchanged { row: made.clone() }
    );

    // The record that was written, handed in to another run, is the same
    // rows.
    let (other, answer) = run_over(WorkDeclaredRecordRead::Document(write.record.clone()));
    assert_image(answer.image(), &[&made]);
    assert_eq!(other.record().expect("no fault"), Some(write.record));
}

#[test]
fn a_refusal_is_an_answer_and_a_fault_is_not() {
    let kim = WorkMemberSeat::new(MobIncarnationId::mint(), 1);
    let seated = WorkRegisterSeatAnswer::Seated(kim);

    // An input out of its order is the caller's fault: before the open,
    // and before the record is read.
    let mut rows = WorkDeclaredRows::new();
    assert_eq!(
        rows.declare(&pricing(), seated, false, NO_BASIS),
        Err(WorkDeclaredRowsFault::Invalid(
            WorkDeclaredRowsInvalid::OutOfOrder
        ))
    );
    rows.open(true, 8).expect("the run opens");
    assert_eq!(
        rows.open(true, 8),
        Err(WorkDeclaredRowsFault::Invalid(
            WorkDeclaredRowsInvalid::AlreadyOpened
        ))
    );
    assert_eq!(
        rows.withdraw(&pricing().slot()),
        Err(WorkDeclaredRowsFault::Invalid(
            WorkDeclaredRowsInvalid::OutOfOrder
        ))
    );
    assert_eq!(
        rows.write_ended(WorkDeclaredWriteOutcome::Written),
        Err(WorkDeclaredRowsFault::Invalid(
            WorkDeclaredRowsInvalid::OutOfOrder
        ))
    );

    // A refusal is the machine's answer.
    rows.adopt_record(
        &WorkDeclaredRecordRead::NoDocument,
        WorkDeclaredSpeaking::Speaks,
    )
    .expect("the record is handed in");
    assert_eq!(
        rows.declare(
            &pricing(),
            WorkRegisterSeatAnswer::NotSeated,
            false,
            NO_BASIS
        ),
        Ok(Err(WorkDeclaredRowsRefusal::MemberNotSeated))
    );
    assert_eq!(
        rows.declare(
            &pricing(),
            WorkRegisterSeatAnswer::NotKnown,
            false,
            NO_BASIS
        ),
        Ok(Err(WorkDeclaredRowsRefusal::SeatNotKnown))
    );

    // A read that failed: no row is known, no image is stated, and nothing
    // is changed over it.
    let answer = rows
        .adopt_record(
            &WorkDeclaredRecordRead::NotReadable,
            WorkDeclaredSpeaking::Speaks,
        )
        .expect("the read is handed in");
    assert!(matches!(
        answer,
        WorkDeclaredRecordAnswer::HeldNotReadable { .. }
    ));
    assert!(!answer.image().is_stated());
    assert_eq!(answer.image().rows(), None);
    assert!(answer.image().rows_of("ops").is_none());
    assert_eq!(rows.record().expect("no fault"), None);
    assert_eq!(
        rows.declare(&pricing(), seated, false, NO_BASIS),
        Ok(Err(WorkDeclaredRowsRefusal::RecordNotReadable))
    );
    assert_eq!(
        rows.release_with_mob("ops", None, WorkDeclaredMobStanding::NoMob),
        Ok(Err(WorkDeclaredRowsRefusal::RecordNotReadable))
    );

    // A launch that speaks for no composition holds the rows it read, is
    // stated an image of no row, and changes none.
    let mut candidate = WorkDeclaredRows::new();
    candidate.open(true, 8).expect("the run opens");
    let answer = candidate
        .adopt_record(
            &document(1, vec![pricing_row(kim, 1)]),
            WorkDeclaredSpeaking::DoesNotSpeak,
        )
        .expect("the record is handed in");
    assert!(answer.image().is_stated());
    assert_image(answer.image(), &[]);
    assert_eq!(candidate.speaking(), WorkDeclaredSpeaking::DoesNotSpeak);
    assert_eq!(
        candidate.record().expect("no fault"),
        Some(WorkDeclaredRecord::new(1, vec![pricing_row(kim, 1)]))
    );
    assert_eq!(
        candidate.declare(&pricing(), seated, false, NO_BASIS),
        Ok(Err(WorkDeclaredRowsRefusal::CandidateLaunch))
    );
    assert_eq!(
        candidate.withdraw(&pricing().slot()),
        Ok(Err(WorkDeclaredRowsRefusal::CandidateLaunch))
    );
}

#[test]
fn only_finite_agent_terms_can_restrict_a_member_grant() {
    use crate::{
        WorkDecisionAuthority, WorkDecisionDuration, WorkDecisionIdentity, WorkDecisionSubject,
        WorkDecisionTerms,
    };
    use meerkat_core::{PrincipalKind, PrincipalRef, TrustDomainId};

    let seat = WorkMemberSeat::new(MobIncarnationId::mint(), 1);
    let kim = party("ops", "kim", seat);
    let terms = WorkDecisionTerms {
        authority: WorkDecisionAuthority::AgentConvention,
        subject: WorkDecisionSubject::Topic(WorkDecisionTopic::new("pricing").unwrap()),
        duration: WorkDecisionDuration::Standing,
        expires_at: None,
        review_at: Some(chrono::Utc::now() + chrono::Duration::hours(1)),
    };
    let person = PrincipalRef::in_domain(
        PrincipalKind::Human,
        "editor",
        TrustDomainId::new("ops").unwrap(),
    )
    .unwrap();
    for authority in [
        WorkDecisionAuthority::Person {
            identity: WorkDecisionIdentity::from_authenticated(&person).unwrap(),
        },
        WorkDecisionAuthority::HostDeclaration,
        WorkDecisionAuthority::NonDecidingSource,
    ] {
        let invalid = WorkDecisionTerms {
            authority,
            ..terms.clone()
        };
        assert!(pricing().with_terms(invalid.clone()).is_err());
        let WorkDeclaredContent::Grant(grant) = pricing_row(seat, 1).content else {
            panic!("a grant row");
        };
        assert!(grant.with_terms(invalid).is_err());
    }
    assert!(
        pricing()
            .with_terms(WorkDecisionTerms {
                review_at: None,
                ..terms.clone()
            })
            .is_err()
    );
    assert!(
        pricing()
            .with_terms(WorkDecisionTerms {
                duration: WorkDecisionDuration::Unspecified,
                ..terms.clone()
            })
            .is_err()
    );
    assert!(handover(&kim).with_terms(terms.clone()).is_err());

    let (mut rows, _) = run_over(WorkDeclaredRecordRead::NoDocument);
    let seated = WorkRegisterSeatAnswer::Seated(seat);
    let restricted = pricing().with_terms(terms.clone()).unwrap();
    let made = write_of_declare(
        rows.declare(&restricted, seated, false, NO_BASIS)
            .unwrap()
            .unwrap(),
    )
    .made
    .unwrap();
    let WorkDeclaredContent::Grant(grant) = &made.content else {
        panic!("a grant row");
    };
    assert_eq!(grant.terms(), Some(&terms));
    let (mut restored, _) = run_over(document(1, vec![made.clone()]));
    assert_eq!(
        restored.declare(&restricted, seated, false, NO_BASIS),
        Ok(Ok(WorkDeclaredDeclareAnswer::Unchanged { row: made }))
    );
    let once = pricing()
        .with_terms(WorkDecisionTerms {
            duration: WorkDecisionDuration::Once,
            ..terms
        })
        .unwrap();
    for different in [pricing(), once] {
        assert_eq!(
            restored.declare(&different, seated, false, NO_BASIS),
            Ok(Err(WorkDeclaredRowsRefusal::NameInUse))
        );
    }
}

#[test]
fn a_row_whose_seat_ended_is_replaced_and_one_whose_seat_stands_is_not() {
    let incarnation = MobIncarnationId::mint();
    let first = WorkMemberSeat::new(incarnation, 1);
    let second = WorkMemberSeat::new(incarnation, 2);
    let old = pricing_row(first, 1);
    let (mut rows, _) = run_over(document(1, vec![old.clone()]));
    let placed_again = WorkRegisterSeatAnswer::Seated(second);

    // The name holds a row for another seat. While that seat is not known
    // to have ended, the declaration is refused.
    assert_eq!(
        rows.declare(&pricing(), placed_again, false, NO_BASIS),
        Ok(Err(WorkDeclaredRowsRefusal::NameInUse))
    );

    // Where it has ended the write makes the declared row and takes the
    // old one out, which leaves the image at once.
    let write = write_of_declare(
        rows.declare(&pricing(), placed_again, true, NO_BASIS)
            .expect("no fault")
            .expect("no refusal"),
    );
    let new = pricing_row(second, 2);
    assert_eq!(write.made, Some(new.clone()));
    assert_eq!(write.taken_out, vec![old.clone()]);
    assert_eq!(write.record, WorkDeclaredRecord::new(2, vec![new.clone()]));
    assert_image(&write.image, &[]);

    // Known not to have written: the old row is in the image again.
    let ended = rows
        .write_ended(WorkDeclaredWriteOutcome::NotWritten)
        .expect("no fault");
    assert!(matches!(
        ended,
        WorkDeclaredWriteEndAnswer::DidNotLand { .. }
    ));
    assert_image(ended.image(), &[&old]);
    assert_eq!(
        rows.record().expect("no fault"),
        Some(WorkDeclaredRecord::new(1, vec![old]))
    );

    // Made again and known to have written: the declared row is the name's
    // row, of the new generation, and so another reference.
    write_of_declare(
        rows.declare(&pricing(), placed_again, true, NO_BASIS)
            .expect("no fault")
            .expect("no refusal"),
    );
    let landed = rows
        .write_ended(WorkDeclaredWriteOutcome::Written)
        .expect("no fault");
    assert_image(landed.image(), &[&new]);
    assert_eq!(
        rows.row_in(&pricing().slot()).expect("no fault"),
        Some(new.clone())
    );
    let WorkDeclaredContent::Grant(grant) = &new.content else {
        panic!("a grant was declared");
    };
    assert_eq!(
        grant.reference_at(new.generation).expect("a reference"),
        grant_name("pricing@2")
    );
}

#[test]
fn a_write_of_no_known_outcome_leaves_the_row_out_of_the_image_until_the_record_is_read_again() {
    let incarnation = MobIncarnationId::mint();
    let kim = WorkMemberSeat::new(incarnation, 1);
    let lee = WorkMemberSeat::new(incarnation, 3);
    let earlier = party("ops", "kim", kim);
    let grant = pricing_row(kim, 1);
    let succession = handover_row(&earlier, lee, 2);
    let record = document(2, vec![grant.clone(), succession.clone()]);
    let (mut rows, answer) = run_over(record.clone());
    assert_image(answer.image(), &[&grant, &succession]);

    // A withdrawal whose write did not say whether it committed.
    let write = write_of_withdraw(
        rows.withdraw(&pricing().slot())
            .expect("no fault")
            .expect("no refusal"),
    );
    assert_eq!(write.made, None);
    assert_eq!(write.taken_out, vec![grant.clone()]);
    assert_eq!(
        write.record,
        WorkDeclaredRecord::new(3, vec![succession.clone()])
    );
    assert_image(&write.image, &[&succession]);
    let ended = rows
        .write_ended(WorkDeclaredWriteOutcome::OutcomeNotKnown)
        .expect("no fault");
    assert!(matches!(ended, WorkDeclaredWriteEndAnswer::LeftOpen { .. }));
    assert_image(ended.image(), &[&succession]);
    assert!(rows.is_unresolved());

    // Nothing but a read is taken next.
    assert_eq!(
        rows.declare(
            &handover(&earlier),
            WorkRegisterSeatAnswer::Seated(lee),
            false,
            NO_BASIS
        ),
        Err(WorkDeclaredRowsFault::Invalid(
            WorkDeclaredRowsInvalid::OutOfOrder
        ))
    );
    assert_eq!(rows.record().expect("no fault"), None);

    // The read decides: the write had not landed, and the row is in the
    // image again.
    let answer = rows
        .adopt_record(&record, WorkDeclaredSpeaking::Speaks)
        .expect("the record is handed in");
    assert_image(answer.image(), &[&grant, &succession]);
    assert!(!rows.is_unresolved());

    // The same withdrawal, and this time the read finds it landed.
    write_of_withdraw(
        rows.withdraw(&pricing().slot())
            .expect("no fault")
            .expect("no refusal"),
    );
    rows.write_ended(WorkDeclaredWriteOutcome::OutcomeNotKnown)
        .expect("no fault");
    let answer = rows
        .adopt_record(
            &document(3, vec![succession.clone()]),
            WorkDeclaredSpeaking::Speaks,
        )
        .expect("the record is handed in");
    assert_image(answer.image(), &[&succession]);
    assert_eq!(rows.row_in(&pricing().slot()).expect("no fault"), None);
}

#[test]
fn a_succession_is_a_row_of_its_own_slot() {
    let incarnation = MobIncarnationId::mint();
    let kim = WorkMemberSeat::new(incarnation, 1);
    let lee = WorkMemberSeat::new(incarnation, 3);
    let earlier = party("ops", "kim", kim);
    let (mut rows, _) = run_over(document(1, vec![pricing_row(kim, 1)]));

    let write = write_of_declare(
        rows.declare(
            &handover(&earlier),
            WorkRegisterSeatAnswer::Seated(lee),
            false,
            NO_BASIS,
        )
        .expect("no fault")
        .expect("no refusal"),
    );
    let made = write.made.expect("the record makes a row");
    assert_eq!(made, handover_row(&earlier, lee, 2));
    assert_eq!(made.content.member(), &party("ops", "lee", lee));
    let slot =
        WorkDeclaredSlot::succession("ops", work("w1"), earlier.clone(), member("ops", "lee"));
    assert_eq!(made.content.slot().expect("a slot"), slot);
    assert_eq!(handover(&earlier).slot(), slot);
    assert_eq!(handover(&earlier).member(), &member("ops", "lee"));
    rows.write_ended(WorkDeclaredWriteOutcome::Written)
        .expect("no fault");

    // A slot that holds no row has nothing to withdraw; the succession's
    // slot holds its row.
    let other = WorkDeclaredSlot::succession("ops", work("w2"), earlier, member("ops", "lee"));
    assert_eq!(
        rows.withdraw(&other),
        Ok(Ok(WorkDeclaredWithdrawAnswer::NothingToWithdraw))
    );
    let write = write_of_withdraw(rows.withdraw(&slot).expect("no fault").expect("no refusal"));
    assert_eq!(write.taken_out, vec![made]);
    assert_image(&write.image, &[&pricing_row(kim, 1)]);
}

#[test]
fn a_release_takes_out_the_rows_of_the_ended_incarnation_and_keeps_the_rest() {
    let ended = MobIncarnationId::mint();
    let later = MobIncarnationId::mint();
    let sales = MobIncarnationId::mint();
    let of_ended = pricing_row(WorkMemberSeat::new(ended, 1), 1);
    let of_later = grant_row("ops", "quotes", "kim", WorkMemberSeat::new(later, 1), 2);
    let of_sales = grant_row("sales", "quotes", "ana", WorkMemberSeat::new(sales, 1), 3);
    let record = document(
        3,
        vec![of_ended.clone(), of_later.clone(), of_sales.clone()],
    );
    let (mut rows, answer) = run_over(record);
    assert_eq!(
        answer
            .image()
            .rows_of("ops")
            .expect("an image is stated")
            .count(),
        2
    );
    assert_eq!(
        answer
            .image()
            .rows_of("sales")
            .expect("an image is stated")
            .cloned()
            .collect::<Vec<_>>(),
        vec![of_sales.clone()]
    );

    // While the incarnation that ended stands still, and for a mob the
    // record holds no row of, every row is kept and nothing is owed.
    for kept in [
        rows.release_with_mob("ops", Some(ended), WorkDeclaredMobStanding::Stands(ended)),
        rows.release_with_mob("legal", None, WorkDeclaredMobStanding::NotKnown),
    ] {
        match kept {
            Ok(Ok(WorkDeclaredReleaseAnswer::RowsKept { image })) => {
                assert_image(&image, &[&of_ended, &of_later, &of_sales]);
            }
            other => panic!("every row is kept: {other:?}"),
        }
    }
    assert!(rows.owed_releases().is_empty());

    // The incarnation ended and a later one stands: its row leaves, the
    // later incarnation's row and the other mob's row stay.
    let write = write_of_release(
        rows.release_with_mob("ops", Some(ended), WorkDeclaredMobStanding::Stands(later))
            .expect("no fault")
            .expect("no refusal"),
    );
    assert_eq!(write.taken_out, vec![of_ended]);
    assert_eq!(write.made, None);
    assert_eq!(write.record.revision, 4);
    assert_image(&write.image, &[&of_later, &of_sales]);
    let landed = rows
        .write_ended(WorkDeclaredWriteOutcome::Written)
        .expect("no fault");
    assert_image(landed.image(), &[&of_later, &of_sales]);

    // The ended incarnation is not known and no mob stands: every row of
    // the mob leaves.
    let write = write_of_release(
        rows.release_with_mob("ops", None, WorkDeclaredMobStanding::NoMob)
            .expect("no fault")
            .expect("no refusal"),
    );
    assert_eq!(write.taken_out, vec![of_later]);
    assert_image(&write.image, &[&of_sales]);
}

#[test]
fn a_row_is_declared_for_a_mob_member_under_a_name_its_reference_can_hold() {
    let seat = WorkMemberSeat::new(MobIncarnationId::mint(), 1);

    // A declaration names a mob member.
    let principal = WorkOwnerKey::principal("operator").expect("a principal's key");
    assert!(
        WorkDeclaration::grant(
            grant_name("pricing"),
            principal.clone(),
            work("w1"),
            scope(&["pricing"]),
        )
        .is_err()
    );
    assert!(
        WorkDeclaration::succession(
            work("w1"),
            party("ops", "kim", seat),
            principal.clone(),
            WorkDeclaredSuccessionBasis::SeatEnded,
        )
        .is_err()
    );
    // A row is held by a mob member in a seat.
    let unseated = WorkOrderParty::local(principal).expect("a principal");
    assert!(
        WorkDeclaredGrant::new(
            grant_name("pricing"),
            unseated.clone(),
            work("w1"),
            scope(&["pricing"]),
        )
        .is_err()
    );
    assert!(
        WorkDeclaredSuccession::new(
            work("w1"),
            party("ops", "kim", seat),
            unseated.clone(),
            WorkDeclaredSuccessionBasis::SeatEnded,
        )
        .is_err()
    );
    // The earlier party of a succession is any party.
    assert!(
        WorkDeclaredSuccession::new(
            work("w1"),
            unseated,
            party("ops", "lee", seat),
            WorkDeclaredSuccessionBasis::WorkMoved,
        )
        .is_ok()
    );

    // The longest name gives a reference at every generation; a longer
    // one is no name of a declared grant.
    let longest = "n".repeat(WORK_DECLARED_GRANT_NAME_MAX_BYTES);
    let grant = WorkDeclaredGrant::new(
        grant_name(&longest),
        party("ops", "kim", seat),
        work("w1"),
        scope(&["pricing"]),
    )
    .expect("the longest name");
    assert!(grant.reference_at(u64::MAX).is_ok());
    let too_long = "n".repeat(WORK_DECLARED_GRANT_NAME_MAX_BYTES + 1);
    assert!(
        WorkDeclaration::grant(
            grant_name(&too_long),
            member("ops", "kim"),
            work("w1"),
            scope(&["pricing"]),
        )
        .is_err()
    );
    assert!(
        WorkDeclaredGrant::new(
            grant_name(&too_long),
            party("ops", "kim", seat),
            work("w1"),
            scope(&["pricing"]),
        )
        .is_err()
    );
}

fn use_write(answer: WorkDeclaredUseAnswer) -> WorkDeclaredWrite {
    match answer {
        WorkDeclaredUseAnswer::WriteRequested(write) => write,
    }
}

/// The rows of `record`, in whatever order.
fn assert_record(record: Option<WorkDeclaredRecord>, revision: u64, expected: &[&WorkDeclaredRow]) {
    let record = record.expect("the record is read and no write is open");
    assert_eq!(record.revision, revision);
    assert_eq!(
        record.rows.len(),
        expected.len(),
        "the record holds {record:?}"
    );
    for row in expected {
        assert!(
            record.rows.contains(row),
            "the record holds {row:?}: {record:?}"
        );
    }
}

#[test]
fn whether_the_launch_speaks_is_stated_by_each_read_and_kept_by_nothing() {
    let kim = WorkMemberSeat::new(MobIncarnationId::mint(), 1);
    let seated = WorkRegisterSeatAnswer::Seated(kim);
    let pricing_grant = pricing_row(kim, 1);
    let record = document(1, vec![pricing_grant.clone()]);
    let quotes = WorkDeclaration::grant(
        grant_name("quotes"),
        member("ops", "kim"),
        work("w1"),
        scope(&["quotes"]),
    )
    .expect("a grant");
    let mut rows = WorkDeclaredRows::new();
    rows.open(true, 8).expect("the run opens");
    assert_eq!(rows.speaking(), WorkDeclaredSpeaking::NotRead);

    // A read that did not state it: the rows are the record, no image is
    // stated, and every change is refused. Nothing is held of the launch.
    let answer = rows
        .adopt_record(&record, WorkDeclaredSpeaking::NotRead)
        .expect("the record is handed in");
    assert!(matches!(
        answer,
        WorkDeclaredRecordAnswer::AdoptedSpeakingNotRead { revision: 1, .. }
    ));
    assert!(!answer.image().is_stated());
    assert_eq!(rows.speaking(), WorkDeclaredSpeaking::NotRead);
    assert_record(rows.record().expect("no fault"), 1, &[&pricing_grant]);
    assert_eq!(
        rows.declare(&quotes, seated, false, NO_BASIS),
        Ok(Err(WorkDeclaredRowsRefusal::SpeakingNotRead))
    );
    assert_eq!(
        rows.withdraw(&pricing().slot()),
        Ok(Err(WorkDeclaredRowsRefusal::SpeakingNotRead))
    );
    assert_eq!(
        rows.release_with_mob("ops", None, WorkDeclaredMobStanding::NoMob),
        Ok(Err(WorkDeclaredRowsRefusal::SpeakingNotRead))
    );

    // The next read states that the launch speaks: the same value states
    // the image and takes the change.
    let answer = rows
        .adopt_record(&record, WorkDeclaredSpeaking::Speaks)
        .expect("the record is handed in");
    assert_image(answer.image(), &[&pricing_grant]);
    assert_eq!(rows.speaking(), WorkDeclaredSpeaking::Speaks);
    let write = write_of_declare(
        rows.declare(&quotes, seated, false, NO_BASIS)
            .expect("no fault")
            .expect("no refusal"),
    );
    let quotes_grant = write.made.clone().expect("the declaration makes a row");
    rows.write_ended(WorkDeclaredWriteOutcome::Written)
        .expect("no fault");
    let record = WorkDeclaredRecordRead::Document(write.record);

    // The read after it is refused the reading, which is stated as "does
    // not speak": for that read the image holds no row and a change is
    // refused as a candidate's. What the read before stated is not kept.
    let answer = rows
        .adopt_record(&record, WorkDeclaredSpeaking::DoesNotSpeak)
        .expect("the record is handed in");
    assert_image(answer.image(), &[]);
    assert_eq!(rows.speaking(), WorkDeclaredSpeaking::DoesNotSpeak);
    assert_eq!(
        rows.declare(&quotes, seated, false, NO_BASIS),
        Ok(Err(WorkDeclaredRowsRefusal::CandidateLaunch))
    );
    assert_eq!(
        rows.withdraw(&pricing().slot()),
        Ok(Err(WorkDeclaredRowsRefusal::CandidateLaunch))
    );

    // And at the next read that speaks the rows are in the image again and
    // a change is taken: the run was not marked.
    let answer = rows
        .adopt_record(&record, WorkDeclaredSpeaking::Speaks)
        .expect("the record is handed in");
    assert_image(answer.image(), &[&pricing_grant, &quotes_grant]);
    let write = write_of_withdraw(
        rows.withdraw(&pricing().slot())
            .expect("no fault")
            .expect("no refusal"),
    );
    assert_eq!(write.taken_out, vec![pricing_grant]);
}

#[test]
fn a_read_is_taken_over_a_write_whose_end_was_never_reported() {
    let kim = WorkMemberSeat::new(MobIncarnationId::mint(), 1);
    let grant = pricing_row(kim, 1);
    let record = document(1, vec![grant.clone()]);
    let (mut rows, _) = run_over(record.clone());

    // A withdrawal asks for a write, and the end of that write is never
    // reported: the owner's task ended inside it.
    write_of_withdraw(
        rows.withdraw(&pricing().slot())
            .expect("no fault")
            .expect("no refusal"),
    );
    assert!(rows.is_writing());
    assert_eq!(
        rows.withdraw(&pricing().slot()),
        Err(WorkDeclaredRowsFault::Invalid(
            WorkDeclaredRowsInvalid::OutOfOrder
        )),
        "no change is taken inside a write"
    );

    // A read is taken all the same, and decides: the write had not landed,
    // so the row is in the image again.
    let answer = rows
        .adopt_record(&record, WorkDeclaredSpeaking::Speaks)
        .expect("a read is taken over a write under way");
    assert_image(answer.image(), &[&grant]);
    assert!(!rows.is_writing());
    assert!(!rows.is_unresolved());
    // An end reported late for that write is no input any more.
    assert_eq!(
        rows.write_ended(WorkDeclaredWriteOutcome::Written),
        Err(WorkDeclaredRowsFault::Invalid(
            WorkDeclaredRowsInvalid::OutOfOrder
        ))
    );

    // The same again, and this time the read finds the write landed.
    write_of_withdraw(
        rows.withdraw(&pricing().slot())
            .expect("no fault")
            .expect("no refusal"),
    );
    let answer = rows
        .adopt_record(&document(2, Vec::new()), WorkDeclaredSpeaking::Speaks)
        .expect("a read is taken over a write under way");
    assert_image(answer.image(), &[]);
    assert_eq!(rows.row_in(&pricing().slot()).expect("no fault"), None);
    assert_record(rows.record().expect("no fault"), 2, &[]);
}

#[test]
fn a_succession_is_used_once_and_the_same_declaration_again_is_a_new_row() {
    let incarnation = MobIncarnationId::mint();
    let kim = WorkMemberSeat::new(incarnation, 1);
    let lee = WorkMemberSeat::new(incarnation, 3);
    let earlier = party("ops", "kim", kim);
    let succession = handover_row(&earlier, lee, 1);
    let used = WorkDeclaredRow::new_used(succession.content.clone(), 1);
    let slot = handover(&earlier).slot();
    let (mut rows, answer) = run_over(document(1, vec![succession.clone()]));
    assert_image(answer.image(), &[&succession]);

    // A use names the generation it stood on: one the slot does not hold
    // is refused. A grant is no row a take-over uses.
    assert_eq!(
        rows.use_succession(&slot, 7),
        Ok(Err(WorkDeclaredRowsRefusal::NoSuchRow))
    );
    let (mut grants, _) = run_over(document(1, vec![pricing_row(kim, 1)]));
    assert_eq!(
        grants.use_succession(&pricing().slot(), 1),
        Err(WorkDeclaredRowsFault::Invalid(
            WorkDeclaredRowsInvalid::NotASuccession
        ))
    );

    // The use is a write of the record with the row stated as used, and
    // the row leaves the image where that write begins.
    let write = use_write(
        rows.use_succession(&slot, 1)
            .expect("no fault")
            .expect("no refusal"),
    );
    assert_eq!(write.used, Some(used.clone()));
    assert_eq!(write.made, None);
    assert!(write.taken_out.is_empty());
    assert_eq!(write.record, WorkDeclaredRecord::new(2, vec![used.clone()]));
    assert_image(&write.image, &[]);

    // Known not to have written: the row is not used and is in the image
    // again.
    let ended = rows
        .write_ended(WorkDeclaredWriteOutcome::NotWritten)
        .expect("no fault");
    assert_image(ended.image(), &[&succession]);
    assert_eq!(rows.row_in(&slot).expect("no fault"), Some(succession));

    // Known to have written: the row is used, stays in the record and is
    // in no image, and a second use is refused.
    use_write(
        rows.use_succession(&slot, 1)
            .expect("no fault")
            .expect("no refusal"),
    );
    let landed = rows
        .write_ended(WorkDeclaredWriteOutcome::Written)
        .expect("no fault");
    assert!(matches!(
        landed,
        WorkDeclaredWriteEndAnswer::Landed { revision: 2, .. }
    ));
    assert_image(landed.image(), &[]);
    assert_eq!(rows.row_in(&slot).expect("no fault"), Some(used.clone()));
    assert_record(rows.record().expect("no fault"), 2, &[&used]);
    assert_eq!(
        rows.use_succession(&slot, 1),
        Ok(Err(WorkDeclaredRowsRefusal::AlreadyUsed))
    );

    // Another run that reads the record as written holds the row as used.
    let (mut other, answer) = run_over(WorkDeclaredRecordRead::Document(write.record));
    assert_image(answer.image(), &[]);
    assert_eq!(
        other.use_succession(&slot, 1),
        Ok(Err(WorkDeclaredRowsRefusal::AlreadyUsed))
    );

    // The same declaration again over the used row is never "unchanged":
    // it makes a new row of a new generation and takes the used one out.
    let write = write_of_declare(
        rows.declare(
            &handover(&earlier),
            WorkRegisterSeatAnswer::Seated(lee),
            false,
            NO_BASIS,
        )
        .expect("no fault")
        .expect("no refusal"),
    );
    let anew = handover_row(&earlier, lee, 3);
    assert_eq!(write.made, Some(anew.clone()));
    assert_eq!(write.taken_out, vec![used]);
    let landed = rows
        .write_ended(WorkDeclaredWriteOutcome::Written)
        .expect("no fault");
    assert_image(landed.image(), &[&anew]);

    // The used generation is refused for good; the new one is used once.
    assert_eq!(
        rows.use_succession(&slot, 1),
        Ok(Err(WorkDeclaredRowsRefusal::NoSuchRow))
    );
    let write = use_write(
        rows.use_succession(&slot, 3)
            .expect("no fault")
            .expect("no refusal"),
    );
    assert_eq!(write.used, Some(WorkDeclaredRow::new_used(anew.content, 3)));
}

#[test]
fn a_release_that_could_not_read_the_standing_is_owed_until_one_that_can_settles_it() {
    let ended = MobIncarnationId::mint();
    let later = MobIncarnationId::mint();
    let of_ended = pricing_row(WorkMemberSeat::new(ended, 1), 1);
    let of_later = grant_row("ops", "quotes", "kim", WorkMemberSeat::new(later, 1), 2);
    let record = document(2, vec![of_ended.clone(), of_later.clone()]);
    let owed = vec![WorkDeclaredOwedRelease {
        mob: "ops".to_string(),
        incarnation: ended,
    }];
    let (mut rows, _) = run_over(record.clone());
    assert!(rows.owed_releases().is_empty());

    // It could not be read whether a mob stands under the id: no row
    // leaves the record, the release is owed, and its rows leave the image.
    match rows.release_with_mob("ops", Some(ended), WorkDeclaredMobStanding::NotKnown) {
        Ok(Ok(WorkDeclaredReleaseAnswer::Owed { image })) => assert_image(&image, &[&of_later]),
        other => panic!("the release is owed: {other:?}"),
    }
    assert_eq!(rows.owed_releases(), owed);
    assert_record(rows.record().expect("no fault"), 2, &[&of_ended, &of_later]);
    // The same declaration again over the owed row is not answered
    // "unchanged": the row is in force for nobody until its release is
    // settled.
    assert_eq!(
        rows.declare(
            &pricing(),
            WorkRegisterSeatAnswer::Seated(WorkMemberSeat::new(ended, 1)),
            false,
            NO_BASIS,
        ),
        Ok(Err(WorkDeclaredRowsRefusal::ReleaseOwed))
    );

    // It is kept across a read of the record: the image the read states
    // is without the owed rows.
    let answer = rows
        .adopt_record(&record, WorkDeclaredSpeaking::Speaks)
        .expect("the record is handed in");
    assert_image(answer.image(), &[&of_later]);
    assert_eq!(rows.owed_releases(), owed);

    // A release that names another incarnation does not settle it.
    match rows.release_with_mob("ops", Some(later), WorkDeclaredMobStanding::Stands(later)) {
        Ok(Ok(WorkDeclaredReleaseAnswer::RowsKept { image })) => {
            assert_image(&image, &[&of_later]);
        }
        other => panic!("the later incarnation's row is kept: {other:?}"),
    }
    assert_eq!(rows.owed_releases(), owed);

    // Asked again where the standing reads: a later incarnation stands, so
    // the owed rows leave the record and nothing is owed.
    let write = write_of_release(
        rows.release_with_mob("ops", Some(ended), WorkDeclaredMobStanding::Stands(later))
            .expect("no fault")
            .expect("no refusal"),
    );
    assert_eq!(write.taken_out, vec![of_ended.clone()]);
    assert_image(&write.image, &[&of_later]);
    assert_eq!(
        rows.owed_releases(),
        owed,
        "owed until the write is known to have written"
    );
    let landed = rows
        .write_ended(WorkDeclaredWriteOutcome::Written)
        .expect("no fault");
    assert_image(landed.image(), &[&of_later]);
    assert!(rows.owed_releases().is_empty());

    // The other way: asked again, the incarnation said to have ended is
    // read to stand. Its rows are kept, are in the image again, and
    // nothing is owed.
    let (mut rows, _) = run_over(record);
    assert!(matches!(
        rows.release_with_mob("ops", Some(ended), WorkDeclaredMobStanding::NotKnown),
        Ok(Ok(WorkDeclaredReleaseAnswer::Owed { .. }))
    ));
    match rows.release_with_mob("ops", Some(ended), WorkDeclaredMobStanding::Stands(ended)) {
        Ok(Ok(WorkDeclaredReleaseAnswer::RowsKept { image })) => {
            assert_image(&image, &[&of_ended, &of_later]);
        }
        other => panic!("the rows are kept: {other:?}"),
    }
    assert!(rows.owed_releases().is_empty());

    // A succession whose release is owed is in force for nobody: no
    // take-over uses it, and once the release is settled as kept it is used
    // as any other.
    let kim = party("ops", "kim", WorkMemberSeat::new(ended, 1));
    let succession = handover_row(&kim, WorkMemberSeat::new(ended, 3), 1);
    let slot = handover(&kim).slot();
    let (mut rows, _) = run_over(document(1, vec![succession.clone()]));
    assert!(matches!(
        rows.release_with_mob("ops", Some(ended), WorkDeclaredMobStanding::NotKnown),
        Ok(Ok(WorkDeclaredReleaseAnswer::Owed { .. }))
    ));
    assert_eq!(
        rows.use_succession(&slot, 1),
        Ok(Err(WorkDeclaredRowsRefusal::ReleaseOwed))
    );
    assert!(matches!(
        rows.release_with_mob("ops", Some(ended), WorkDeclaredMobStanding::Stands(ended)),
        Ok(Ok(WorkDeclaredReleaseAnswer::RowsKept { .. }))
    ));
    let write = use_write(
        rows.use_succession(&slot, 1)
            .expect("no fault")
            .expect("no refusal"),
    );
    assert_eq!(
        write.used,
        Some(WorkDeclaredRow::new_used(succession.content, 1))
    );
}

#[test]
fn a_succession_on_the_earlier_seats_end_is_declared_only_where_that_seat_is_known_ended() {
    let incarnation = MobIncarnationId::mint();
    let kim = WorkMemberSeat::new(incarnation, 1);
    let lee = WorkMemberSeat::new(incarnation, 3);
    let earlier = party("ops", "kim", kim);
    let seated = WorkRegisterSeatAnswer::Seated(lee);
    let on_the_seats_end = WorkDeclaration::succession(
        work("w1"),
        earlier.clone(),
        member("ops", "lee"),
        WorkDeclaredSuccessionBasis::SeatEnded,
    )
    .expect("a succession");
    assert!(on_the_seats_end.rests_on_seat_end());
    assert_eq!(on_the_seats_end.earlier(), Some(&earlier));
    assert!(!handover(&earlier).rests_on_seat_end());
    assert!(!pricing().rests_on_seat_end());
    assert_eq!(pricing().earlier(), None);

    // The earlier seat stands, is one the host cannot tell about, or could
    // not be read: nothing is declared.
    let (mut rows, _) = run_over(WorkDeclaredRecordRead::NoDocument);
    for (fact, refusal) in [
        (
            WorkSeatEndFact::Stands,
            WorkDeclaredRowsRefusal::EarlierSeatNotEnded,
        ),
        (
            WorkSeatEndFact::CannotTell,
            WorkDeclaredRowsRefusal::EarlierSeatNotEnded,
        ),
        (
            WorkSeatEndFact::NotKnown,
            WorkDeclaredRowsRefusal::SeatNotKnown,
        ),
    ] {
        assert_eq!(
            rows.declare(&on_the_seats_end, seated, false, fact),
            Ok(Err(refusal)),
            "{fact:?}"
        );
    }
    assert_record(rows.record().expect("no fault"), 0, &[]);

    // The host's record says it ended: the succession is declared.
    let write = write_of_declare(
        rows.declare(&on_the_seats_end, seated, false, WorkSeatEndFact::Ended)
            .expect("no fault")
            .expect("no refusal"),
    );
    let made = write.made.expect("the declaration makes a row");
    assert_eq!(made.content.member(), &party("ops", "lee", lee));
    assert!(!made.used);

    // A succession that rests on the host's own statement is not asked of
    // the earlier seat: it is declared while that seat stands.
    let (mut moved, _) = run_over(WorkDeclaredRecordRead::NoDocument);
    write_of_declare(
        moved
            .declare(&handover(&earlier), seated, false, WorkSeatEndFact::Stands)
            .expect("no fault")
            .expect("no refusal"),
    );
}

#[test]
fn every_name_a_narrower_door_admits_is_a_name_of_a_declared_grant_at_every_generation() {
    let seat = WorkMemberSeat::new(MobIncarnationId::mint(), 1);
    // A host's door may admit names of at most 200 bytes: each is within
    // the format's own bound, at the first and at the last generation.
    for length in [1, 199, 200] {
        let name = "n".repeat(length);
        assert!(
            WorkDeclaration::grant(
                grant_name(&name),
                member("ops", "kim"),
                work("w1"),
                scope(&["pricing"]),
            )
            .is_ok(),
            "{length}"
        );
        let grant = WorkDeclaredGrant::new(
            grant_name(&name),
            party("ops", "kim", seat),
            work("w1"),
            scope(&["pricing"]),
        )
        .expect("a name a door admits");
        for generation in [1, u64::MAX] {
            assert!(grant.reference_at(generation).is_ok(), "{length}");
        }
    }
    // A name may itself hold `@`: the generation follows the last one.
    let grant = WorkDeclaredGrant::new(
        grant_name("team@pricing"),
        party("ops", "kim", seat),
        work("w1"),
        scope(&["pricing"]),
    )
    .expect("a name with the separator in it");
    assert_eq!(
        grant.reference_at(4).expect("a reference"),
        grant_name("team@pricing@4")
    );
}

/// The reasons of the rows an image leaves out, by the row.
fn left_out(image: &WorkDeclaredImage) -> Vec<(WorkDeclaredRow, WorkDeclaredLeftOut)> {
    image
        .left_out()
        .iter()
        .map(|left| (left.row.clone(), left.reason))
        .collect()
}

#[test]
fn an_image_names_the_rows_it_leaves_out_and_carries_its_order() {
    let incarnation = MobIncarnationId::mint();
    let kim = WorkMemberSeat::new(incarnation, 1);
    let lee = WorkMemberSeat::new(incarnation, 3);
    let earlier = party("ops", "kim", kim);
    let grant = pricing_row(kim, 1);
    let succession = handover_row(&earlier, lee, 2);
    let used = WorkDeclaredRow::new_used(succession.content.clone(), 2);
    let record = document(2, vec![grant.clone(), succession.clone()]);
    let slot = handover(&earlier).slot();
    let (mut rows, first) = run_over(record);

    // An image of every row leaves none out. Its order is the record's
    // revision and its step among the images stated at it.
    assert_image(first.image(), &[&grant, &succession]);
    assert!(first.image().left_out().is_empty());
    assert_eq!(first.image().order().revision, 2);

    // A use under way: the row is left out as open under a write, and the
    // image is later than the one before it at the same revision.
    let write = use_write(
        rows.use_succession(&slot, 2)
            .expect("no fault")
            .expect("no refusal"),
    );
    assert_image(&write.image, &[&grant]);
    assert_eq!(
        left_out(&write.image),
        vec![(succession, WorkDeclaredLeftOut::OpenUnderAWrite)]
    );
    assert_eq!(write.image.order().revision, 2);
    assert!(write.image.order() > first.image().order());

    // Written: the row is left out as used, at the next revision, which
    // is later than every image of the revision before.
    let landed = rows
        .write_ended(WorkDeclaredWriteOutcome::Written)
        .expect("no fault");
    assert_eq!(
        left_out(landed.image()),
        vec![(used.clone(), WorkDeclaredLeftOut::Used)]
    );
    assert_eq!(landed.image().order().revision, 3);
    assert_eq!(landed.image().order().step, 1);
    assert!(landed.image().order() > write.image.order());

    // A release that could not read the standing: the grant is left out
    // as owed; the used row keeps its own reason.
    let owed =
        match rows.release_with_mob("ops", Some(incarnation), WorkDeclaredMobStanding::NotKnown) {
            Ok(Ok(WorkDeclaredReleaseAnswer::Owed { image })) => image,
            other => panic!("the release is owed: {other:?}"),
        };
    assert_image(&owed, &[]);
    let named = left_out(&owed);
    assert_eq!(named.len(), 2);
    assert!(named.contains(&(grant, WorkDeclaredLeftOut::ReleaseOwed)));
    assert!(named.contains(&(used.clone(), WorkDeclaredLeftOut::Used)));
    assert!(owed.order() > landed.image().order());
    assert_eq!(owed.left_out_of("sales").count(), 0);
    assert_eq!(owed.left_out_of("ops").count(), 2);

    // A declaration under way: the row it makes is left out as open,
    // with the generation the write would give it.
    let write = write_of_declare(
        rows.declare(
            &handover(&earlier),
            WorkRegisterSeatAnswer::Seated(lee),
            false,
            NO_BASIS,
        )
        .expect("no fault")
        .expect("no refusal"),
    );
    let made = write.made.clone().expect("a declaration makes a row");
    assert_eq!(made.generation, 4);
    assert!(
        left_out(&write.image).contains(&(made, WorkDeclaredLeftOut::OpenUnderAWrite)),
        "the row a write under way makes is named as open"
    );
    assert!(
        left_out(&write.image).contains(&(used, WorkDeclaredLeftOut::OpenUnderAWrite)),
        "the used row the declaration takes out is open under that write"
    );

    // An image that states no rows names none, and is still later than
    // the image before it: a load brought to it answers "not known".
    let before = write.image.order();
    let unread = rows
        .adopt_record(
            &WorkDeclaredRecordRead::NotReadable,
            WorkDeclaredSpeaking::Speaks,
        )
        .expect("a read that failed is handed in");
    assert!(!unread.image().is_stated());
    assert!(unread.image().left_out().is_empty());
    assert!(unread.image().order() > before);
}

/// A record does not go back inside one run: a read that finds a revision
/// below the highest the run read as a record or wrote is no record of
/// that run (here the run read it with an image stated; the row below is
/// of a record read or written with none).
/// It is answered as a read that failed, in both ways it can come (a
/// document of a lower revision; no document where one stood), no image is
/// stated, and a read at or above that revision is taken again.
#[test]
fn a_read_below_the_highest_revision_of_the_run_is_answered_as_not_readable() {
    let kim = WorkMemberSeat::new(MobIncarnationId::mint(), 1);
    let grant = pricing_row(kim, 1);
    let record = document(2, vec![grant.clone()]);
    for below in [
        document(1, vec![grant.clone()]),
        WorkDeclaredRecordRead::NoDocument,
    ] {
        let (mut rows, first) = run_over(record.clone());
        assert_image(first.image(), &[&grant]);
        assert_eq!(first.image().order().revision, 2);

        let answer = rows
            .adopt_record(&below, WorkDeclaredSpeaking::Speaks)
            .expect("the read is handed in");
        assert!(
            matches!(answer, WorkDeclaredRecordAnswer::HeldNotReadable { .. }),
            "{below:?}: {answer:?}"
        );
        assert!(!answer.image().is_stated());
        assert!(
            answer.image().order() > first.image().order(),
            "the image of no rows is later than the one before: a load is brought to it"
        );
        assert_eq!(rows.record().expect("no fault"), None);
        assert_eq!(
            rows.declare(
                &pricing(),
                WorkRegisterSeatAnswer::Seated(kim),
                false,
                NO_BASIS
            ),
            Ok(Err(WorkDeclaredRowsRefusal::RecordNotReadable))
        );

        // A read at the revision the run stated is taken again.
        let again = rows
            .adopt_record(&record, WorkDeclaredSpeaking::Speaks)
            .expect("the record is handed in");
        match &again {
            WorkDeclaredRecordAnswer::Adopted { revision: 2, image } => {
                assert_image(image, &[&grant]);
            }
            other => panic!("the record at its revision is adopted: {other:?}"),
        }
        assert!(again.image().order() > answer.image().order());
    }

    // A run that stated no image above revision 0 takes "no document" as
    // the record of no row, each time.
    let (mut rows, _) = run_over(WorkDeclaredRecordRead::NoDocument);
    match rows
        .adopt_record(
            &WorkDeclaredRecordRead::NoDocument,
            WorkDeclaredSpeaking::Speaks,
        )
        .expect("the record is handed in")
    {
        WorkDeclaredRecordAnswer::Adopted { revision: 0, image } => assert_image(&image, &[]),
        other => panic!("a record with no document is a record of no row: {other:?}"),
    }
}

/// What a read is measured against is the highest revision the run read
/// as a record or wrote, whether or not an image was stated at it. A read
/// that did not state whether the launch speaks adopts its rows and states
/// no image: a later read below it is still no record of the run. The same
/// holds for a run whose reads above 0 all stated no image, and for a
/// revision the run itself wrote.
#[test]
fn a_read_below_a_revision_the_run_read_or_wrote_without_an_image_is_not_readable() {
    let kim = WorkMemberSeat::new(MobIncarnationId::mint(), 1);
    let grant = pricing_row(kim, 1);
    let not_readable = |answer: &WorkDeclaredRecordAnswer, what: &str| {
        assert!(
            matches!(answer, WorkDeclaredRecordAnswer::HeldNotReadable { .. }),
            "{what}: {answer:?}"
        );
        assert!(!answer.image().is_stated(), "{what}");
    };

    // An image is stated at 1; a read at 3 does not state whether the
    // launch speaks; a read at 2 is below what the run read.
    let (mut rows, first) = run_over(document(1, vec![grant.clone()]));
    assert_eq!(first.image().order().revision, 1);
    let unstated = rows
        .adopt_record(&document(3, Vec::new()), WorkDeclaredSpeaking::NotRead)
        .expect("the record is handed in");
    assert!(
        matches!(
            unstated,
            WorkDeclaredRecordAnswer::AdoptedSpeakingNotRead { revision: 3, .. }
        ),
        "{unstated:?}"
    );
    let between = rows
        .adopt_record(
            &document(2, vec![grant.clone()]),
            WorkDeclaredSpeaking::Speaks,
        )
        .expect("the read is handed in");
    not_readable(&between, "a read between the stated and the read revision");
    match rows
        .adopt_record(&document(3, Vec::new()), WorkDeclaredSpeaking::Speaks)
        .expect("the record is handed in")
    {
        WorkDeclaredRecordAnswer::Adopted { revision: 3, image } => assert_image(&image, &[]),
        other => panic!("the record at the revision the run read is adopted: {other:?}"),
    }

    // A run whose only read above 0 stated no image: "no document" is
    // below what it read.
    let mut rows = WorkDeclaredRows::new();
    rows.open(true, 8).expect("the run opens");
    let unstated = rows
        .adopt_record(&document(2, vec![grant]), WorkDeclaredSpeaking::NotRead)
        .expect("the record is handed in");
    assert!(
        matches!(
            unstated,
            WorkDeclaredRecordAnswer::AdoptedSpeakingNotRead { revision: 2, .. }
        ),
        "{unstated:?}"
    );
    let none = rows
        .adopt_record(
            &WorkDeclaredRecordRead::NoDocument,
            WorkDeclaredSpeaking::Speaks,
        )
        .expect("the read is handed in");
    not_readable(&none, "no document after a record was read");

    // A revision the run itself wrote counts as one it read.
    let (mut rows, _) = run_over(WorkDeclaredRecordRead::NoDocument);
    let _write = write_of_declare(
        rows.declare(
            &pricing(),
            WorkRegisterSeatAnswer::Seated(kim),
            false,
            NO_BASIS,
        )
        .expect("no fault")
        .expect("no refusal"),
    );
    rows.write_ended(WorkDeclaredWriteOutcome::Written)
        .expect("no fault");
    let back = rows
        .adopt_record(
            &WorkDeclaredRecordRead::NoDocument,
            WorkDeclaredSpeaking::Speaks,
        )
        .expect("the read is handed in");
    not_readable(&back, "no document after the run wrote revision 1");
}
