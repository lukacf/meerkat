//! The mob runtime's answers for the responsibility register.
//!
//! A register input that names a mob member stands on answers only the
//! member's host has ([`meerkat::WorkRegisterHostFacts`]): the seat the
//! member holds now, whether it holds a decision grant, and whether the
//! host seated it on a responsibility another party held.
//! [`MobWorkRegisterHostFacts`] gives them for the members of ONE mob.
//!
//! Where each answer comes from:
//!
//! - A **seat** is read from the machine state the mob's actor publishes,
//!   exactly as for work orders ([`crate::MobWorkOrderHostFacts`]).
//! - A **decision grant** and a **succession** are rows of the host's own
//!   record of declared rows ([`meerkat::WorkDeclaredRows`]): a grant is a
//!   name, a member of this mob, one work item and the topics; a
//!   succession is one work item, one earlier party and one later member.
//!   Each row is pinned to the seat its member sat in when the host
//!   declared it. A load of the mob answers both from a table that is the
//!   image of that record for this mob ([`meerkat::WorkDeclaredImage`]):
//!   the rows the record holds for the mob, each under the seat as
//!   recorded.
//!
//! The table is written in one way: the host hands the image the declared
//! rows machine stated to the mob's writer
//! ([`MobWorkDeclaredRowsWriter::bring_to`], taken once for a load from
//! [`crate::MobHandle::work_declared_rows_writer`]), and the writer
//! exchanges the whole table for what the image states of this mob: the
//! rows it holds, and the rows it leaves out with the machine's reason (a
//! write of the record is open over the row, a take-over used it, its
//! release is owed). An image older than the one the table holds changes
//! nothing. Only the machine's shell makes an image, so nothing but an
//! answer of that machine changes what a load answers from. The mob
//! declares nothing, withdraws nothing and pins nothing: which rows the
//! record holds, what a declaration, a withdrawal, a use and the end of a
//! mob do to it, and which rows the image leaves out, is the machine's.
//!
//! A row gives something only to the seat it is pinned to, and only while
//! that seat is the one the mob seats its member in now. A seat the mob
//! places the same member in afterwards holds nothing by it: whoever places
//! or replaces a member under a name places no holder of a grant and no
//! successor. The host declares again, for the new seat, or nothing is
//! granted. Nothing here is read from a profile, a role label, or a name
//! an agent supplies; a name in a question is only the key of a read.
//!
//! The table is kept in memory, in the load of the mob that received it. A
//! mob that is created or resumed starts with no image, and so does a mob
//! whose host read its record and could not: until the host brings an
//! image, a question about a grant or a succession of a member the mob
//! seats is answered "not known"
//! ([`meerkat::WorkDecisionGrantAnswer::NotKnown`],
//! [`meerkat::WorkSuccessionAnswer::NotKnown`]), which a register input
//! reads as "ask again", never as a refusal of the right. So a host that
//! serves the register reads its record and brings the image at every load
//! of a mob, and one that declares nothing says so the same way (a record
//! of no row gives an image of no row). A restart is not a grant, and it
//! takes none away either: once the image is brought, a row whose seat
//! still stands is in force as before, and a row whose member was placed
//! again is in the table and gives nothing. A mob that is stopped and
//! lifted again inside one load keeps its table: that is the same load.
//! The mob writes no event for a row; the host that keeps the record emits
//! its own.
//!
//! How one row stands in this load is one read
//! ([`MobWorkRegisterHostFacts::declared_row_standing`]): in force, not in
//! force with its reason, or not known. The grant answer, the succession
//! answer and the hold of a commit ask that same reading for the rows
//! that answer their question and decide nothing beside it. So where a
//! write of the record is open over a row, a question that row would
//! answer is "not known" (ask again), never "not granted": a reading that
//! was not made is not a negative standing.
//!
//! A take-over stands on a succession and USES it: before anything is taken
//! over, the register asks the host to write, in its record, that the row
//! is used ([`meerkat::WorkRegisterHostFacts::use_succession`]). A mob
//! keeps no record and writes none, so it serves that write through a door
//! the host gives it ([`MobWorkSuccessionUses`], installed through the
//! writer: [`MobWorkDeclaredRowsWriter::serve_uses`]). The mob finds the
//! row in its own table, from the question, never from a name the caller
//! supplies, and hands the door the row's slot and generation; the host's
//! record decides. A load with no door serves no use, and no take-over is
//! made on a succession of it. Once the use is written the image leaves
//! the row out as used, the succession answer is "used" with the row's
//! generation, and the take-over's commit is held on exactly that.
//!
//! An answer does not admit a register input by itself: it was read before
//! the input's commit. The commit runs inside this mob's hold
//! ([`WorkRegisterHostFacts::commit_while_current`]), which reads every
//! answer again under the guards every change of them takes and runs the
//! commit only where each is still exactly the answer given.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, Weak};

use meerkat::{
    WorkDecisionGrant, WorkDecisionGrantAnswer, WorkDecisionScope, WorkDeclaredContent,
    WorkDeclaredGrant, WorkDeclaredImage, WorkDeclaredImageOrder, WorkDeclaredLeftOut,
    WorkDeclaredLeftOutRow, WorkDeclaredRow, WorkDeclaredSlot, WorkGrantSource, WorkItemId,
    WorkMemberSeat, WorkOrderHoldAnswer, WorkOrderParty, WorkOwnerKey, WorkRegisterHostAnswer,
    WorkRegisterHostFacts, WorkRegisterSeatAnswer, WorkSeatEndFact, WorkSuccessionAnswer,
    WorkSuccessionUseAnswer, WorkSuccessionUseRefusal,
};

use meerkat_machine_schema::catalog::dsl::work_declared_rows_lifecycle::{
    WorkDeclaredRowKind, WorkImagePlace, WorkRowChoice, WorkRowObservation, WorkRowRead,
};

use crate::ids::MobId;
use crate::work_order_host::{MobWorkOrderHostFacts, MobWorkOrderMemberAnswer};

/// Why the mob did not take a call of a host of the register. Nothing was
/// written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MobWorkRegisterHostError {
    /// The handle is not on the owner's lane, or it acts for an agent.
    /// Only the host is given the writer of a mob's table.
    #[error("only the mob's host writes the table of declared rows")]
    NotTheHost,
    /// The writer of this load's table was taken already. A load has one
    /// writer: the table is as true as its one holder.
    #[error("the writer of this load's table of declared rows was taken already")]
    WriterTaken,
    /// The image is older than the one the table holds
    /// ([`meerkat::WorkDeclaredImageOrder`]): the table is as it was.
    #[error("the image is older than the one the mob's table holds")]
    OlderImage,
}

/// The host's door for the use of a succession: the one write of the
/// host's record of declared rows that a take-over asks for
/// ([`meerkat::WorkRegisterHostFacts::use_succession`]).
///
/// A mob keeps no record and writes none. The host that keeps the record
/// gives the load this door through the writer it took
/// ([`MobWorkDeclaredRowsWriter::serve_uses`]). A load with no door serves
/// no use ([`WorkSuccessionUseAnswer::NotServed`]), and no take-over is
/// made on a succession of it.
///
/// The contract of the door:
///
/// - It enters the host's shell of the declared rows machine
///   ([`meerkat::WorkDeclaredRows`]) by the same one function as every
///   request of the host's own door: the record is read, the owed
///   releases of that mob are settled, then the input is given
///   ([`meerkat::WorkDeclaredRows::use_succession`]), all inside the
///   section that owns the record's serialization until the store call of
///   the write has ended.
/// - Its record decides. It answers
///   [`WorkSuccessionUseRefusal::NoSuchRow`] for a slot or a generation
///   its record does not hold, whatever a load's table said: the mob's
///   table is never the authority for the write.
/// - It answers [`WorkSuccessionUseAnswer::Written`] only for a write it
///   saw end as written, and only after it brought the image that leaves
///   the used row out to this load's writer.
/// - It answers [`WorkSuccessionUseAnswer::NotKnown`] where its shell
///   refuses the use because the latest read did not state whether the
///   launch speaks, for a write under way, one that ended with no known
///   outcome or did not write, and for a record it could not read; and
///   [`WorkSuccessionUseAnswer::NotServed`] in both cases in which it
///   serves no use: its launch speaks for no composition, or its records
///   keep nothing.
/// - Where its write ended with no known outcome it reads its record once
///   more before it answers, in the same call and the same section, and
///   brings what that read states to this load's writer. Its answer stays
///   [`WorkSuccessionUseAnswer::NotKnown`]: the table then says whether
///   the use was written, and the same use asked again is completed on a
///   row the table names as used or asked again on a row still in force.
/// - It is called on the task of the member that takes over. The mob's
///   actor is not on the path, and the mob holds nothing while it waits.
///
/// The HOST keeps the door, for the life of the load, beside the load's
/// writer: the load holds it weakly and keeps nothing of the host alive.
/// A use call in flight keeps the door until that call ends: until then
/// the door can still be asked and a writer it owns is not dropped, and
/// its drop then runs on the task of the member that asked; a host that
/// must end at once drops the writer itself. A door that no use call holds
/// and the load can no longer reach is asked nothing, and the use is "not
/// known". So, once no use call holds the door, every arrangement ends
/// with the host, a door that owns the load's writer included (the writer
/// is dropped with the door, and the table is then left with no image); a
/// door that reaches its shell another way is still the plainer one.
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait MobWorkSuccessionUses: Send + Sync {
    /// Write, in the host's record, that a take-over uses the succession
    /// of `slot` at `generation`. The mob read both from the row of its
    /// own table that answered the succession.
    async fn use_succession(
        &self,
        slot: &WorkDeclaredSlot,
        generation: u64,
    ) -> WorkSuccessionUseAnswer;
}

/// How a declared row stands in one load of its mob
/// ([`MobWorkRegisterHostFacts::declared_row_standing`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MobWorkDeclaredRowStanding {
    /// The row is in the mob's table, the seat it is pinned to is the seat
    /// the mob seats its member in now, and the launch speaks for its
    /// composition: the row gives what it declares.
    InForce,
    /// The row is not in force, for this reason.
    NotInForce(MobWorkDeclaredRowNotInForce),
    /// What the answer stands on could not be read: no image was brought
    /// to this load; the image leaves the row out because a write of the
    /// record is open over it, or because its release is owed and its
    /// seat is not known to have ended; the row's seat is the member's
    /// seat and the image does not name the row at all (an image older
    /// than the row); the roster is being changed; or the row is declared
    /// for another mob. Not an error: the same read answers once the host
    /// has read its record again.
    NotKnown,
}

/// Why a declared row is not in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MobWorkDeclaredRowNotInForce {
    /// The seat the row is pinned to has ended: the mob's record says so,
    /// or the mob seats the member in a seat of another incarnation of the
    /// mob. The row stays in the record until the host withdraws it or
    /// declares in its place.
    SeatEnded,
    /// The mob seats no such member now and does not know that the row's
    /// seat has ended: the member is being retired, its session binding is
    /// away, or this host cannot bind it.
    MemberNotSeated,
    /// The launch speaks for no composition: it answers no declared row as
    /// in force, whatever a record holds.
    CandidateLaunch,
    /// A take-over used the row: the record holds it as used. A used row
    /// is not a withdrawn row: it gives its later party the one take-over
    /// its use was written for until that take-over is made. The
    /// succession answer says so with the row's generation, and that
    /// take-over is held on it. A host that takes a succession back, used
    /// or not, withdraws it; its same declaration again makes a new row.
    Used,
    // Append new reasons to preserve the numeric values in existing hosts.
    /// The grant reached its delegation, review or expiry deadline.
    Expired,
}

/// Where the table holds a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placed {
    /// No image is stated.
    NoImage,
    /// The image holds the row.
    InImage,
    /// The image names the row as left out, for this reason.
    LeftOut(WorkDeclaredLeftOut),
    /// The image is stated and does not name the row.
    Absent,
}

impl From<WorkRowRead> for MobWorkDeclaredRowStanding {
    fn from(read: WorkRowRead) -> Self {
        use MobWorkDeclaredRowNotInForce as Reason;
        match read {
            WorkRowRead::Unknown => Self::NotKnown,
            WorkRowRead::InForce => Self::InForce,
            WorkRowRead::CandidateLaunch => Self::NotInForce(Reason::CandidateLaunch),
            WorkRowRead::SeatEnded => Self::NotInForce(Reason::SeatEnded),
            WorkRowRead::Used => Self::NotInForce(Reason::Used),
            WorkRowRead::MemberNotSeated => Self::NotInForce(Reason::MemberNotSeated),
            WorkRowRead::Expired => Self::NotInForce(Reason::Expired),
        }
    }
}

/// The grant the register records for the row of `grant` at `generation`:
/// its reference is the row's ([`WorkDeclaredGrant::reference_at`]), its
/// source the host's declaration of the grant's name.
fn answered_grant(grant: &WorkDeclaredGrant, generation: u64) -> Option<WorkDecisionGrant> {
    let reference = grant.reference_at(generation).ok()?;
    let source = WorkGrantSource::host_declaration(grant.name().as_str()).ok()?;
    let answer = WorkDecisionGrant::new(reference, source);
    Some(match grant.terms() {
        Some(terms) => answer.with_terms(terms.clone()),
        None => answer,
    })
}

/// The table of one load: the image of the host's record for this mob.
#[derive(Debug, Default)]
struct Table {
    /// The rows of the image that are declared for this mob; `None` while
    /// no image is stated.
    rows: Option<Vec<WorkDeclaredRow>>,
    /// The rows declared for this mob that the image leaves out, each
    /// with the machine's reason.
    left_out: Vec<WorkDeclaredLeftOutRow>,
    /// The order of the image the table holds; `None` before the first.
    order: Option<WorkDeclaredImageOrder>,
}

impl Table {
    /// Every row the table names, in the image or left out of it, with
    /// where it stands; `None` while no image is stated.
    fn named(&self) -> Option<impl Iterator<Item = (&WorkDeclaredRow, Placed)> + '_> {
        let rows = self.rows.as_ref()?;
        Some(
            rows.iter().map(|row| (row, Placed::InImage)).chain(
                self.left_out
                    .iter()
                    .map(|left| (&left.row, Placed::LeftOut(left.reason))),
            ),
        )
    }

    /// Where the table holds exactly `row` (its content and generation).
    fn place(&self, row: &WorkDeclaredRow) -> Placed {
        let Some(mut named) = self.named() else {
            return Placed::NoImage;
        };
        named
            .find(|(known, _)| known.content == row.content && known.generation == row.generation)
            .map_or(Placed::Absent, |(_, placed)| placed)
    }

    /// The grant rows held by exactly `party` (the member AND the seat),
    /// for `work`, that cover `scope`, in the order of their names;
    /// `None` while no image is stated.
    fn grants_for(
        &self,
        party: &WorkOrderParty,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
    ) -> Option<Vec<(&WorkDeclaredGrant, u64, Placed)>> {
        let mut grants: Vec<_> = self
            .named()?
            .filter_map(|(row, placed)| match &row.content {
                WorkDeclaredContent::Grant(grant)
                    if grant.holder() == party
                        && grant.work() == work
                        && grant.scope().covers(scope) =>
                {
                    Some((grant, row.generation, placed))
                }
                _ => None,
            })
            .collect();
        grants.sort_by(|(one, one_generation, _), (other, other_generation, _)| {
            one.name()
                .cmp(other.name())
                .then(one_generation.cmp(other_generation))
        });
        Some(grants)
    }

    /// The succession rows of exactly this work, earlier party and later
    /// party (the member AND the seat), in the order of their generations;
    /// `None` while no image is stated.
    fn successions_of(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
    ) -> Option<Vec<(u64, Placed)>> {
        let mut successions: Vec<_> = self
            .named()?
            .filter_map(|(row, placed)| match &row.content {
                WorkDeclaredContent::Succession(succession)
                    if succession.work() == work
                        && succession.earlier() == earlier
                        && succession.later() == later =>
                {
                    Some((row.generation, placed))
                }
                _ => None,
            })
            .collect();
        successions.sort_by_key(|(generation, _)| *generation);
        Some(successions)
    }
}

/// The table one load of a mob answers its declared rows from: the image
/// of the host's record for this mob. A builder makes one with no image,
/// so a mob that is created or resumed answers "not known" until its host
/// brings one.
#[derive(Default)]
pub(crate) struct MobWorkRegisterRecords {
    table: RwLock<Table>,
    /// Whether the writer of this load's table was taken.
    writer_taken: AtomicBool,
    /// The host's door for the use of a succession, held weakly: the host
    /// keeps it. `None` while the host gave none, and then this load
    /// serves no use.
    uses: RwLock<Option<Weak<dyn MobWorkSuccessionUses>>>,
}

/// The door of a load for the use of a succession, as the load reaches it
/// now.
enum Door {
    /// The host gave none: the load serves no use.
    NotGiven,
    /// The host gave one and it can no longer be reached: nothing is
    /// asked.
    Gone,
    /// The door.
    There(Arc<dyn MobWorkSuccessionUses>),
}

impl std::fmt::Debug for MobWorkRegisterRecords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MobWorkRegisterRecords")
            .field("table", &self.table)
            .field("writer_taken", &self.writer_taken)
            .finish_non_exhaustive()
    }
}

impl MobWorkRegisterRecords {
    fn read(&self) -> RwLockReadGuard<'_, Table> {
        self.table.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The host's door for the use of a succession, as it is reached now.
    fn door(&self) -> Door {
        match self
            .uses
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            None => Door::NotGiven,
            Some(door) => door.upgrade().map_or(Door::Gone, Door::There),
        }
    }

    /// Exchange the whole table for what `image` states of the mob
    /// `mob_id`, unless the image is older than the one the table holds.
    fn exchange(
        &self,
        mob_id: &str,
        image: &WorkDeclaredImage,
    ) -> Result<(), MobWorkRegisterHostError> {
        let mut table = self.table.write().unwrap_or_else(PoisonError::into_inner);
        if table.order.is_some_and(|held| image.order() < held) {
            return Err(MobWorkRegisterHostError::OlderImage);
        }
        table.rows = image.rows_of(mob_id).map(|rows| rows.cloned().collect());
        table.left_out = image.left_out_of(mob_id).cloned().collect();
        table.order = Some(image.order());
        Ok(())
    }

    /// Leave the table with no image: its writer is gone, so nothing
    /// brings it to its host's record any more.
    fn forget_image(&self) {
        let mut table = self.table.write().unwrap_or_else(PoisonError::into_inner);
        table.rows = None;
        table.left_out.clear();
    }
}

/// The writer of the table one load of a mob answers its declared rows
/// from.
///
/// A host takes it from the mob's handle
/// ([`crate::MobHandle::work_declared_rows_writer`]), ONCE for a load, and
/// keeps it beside the declared rows machine of its realm
/// ([`meerkat::WorkDeclaredRows`]). After every answer of that machine that
/// states an image (a read of the record, a write it asks for, the end of
/// that write) the host hands the image here, for each mob it has loaded.
///
/// The table is as true as the one holder of the writer. An image proves a
/// machine, not whose record it was: any value of the declared rows shell
/// states images, so what a load answers from is the record of whoever
/// holds this writer and nothing more. That is why a load gives one writer
/// and no second, and why the writer is not `Clone`.
///
/// The writer is the capability. The lane is checked where it is taken
/// (the handle on the owner's lane that acts for no agent) and nowhere
/// after: whoever holds the writer brings the table and gives the door,
/// and no call of the writer reads a lane.
///
/// A host keeps the writer, and the one declared rows machine it brings
/// the images of, for the life of the load. Where the writer is dropped,
/// the table is left with no image and the load answers "not known" from
/// then on: nothing brings it to its host's record any more, and a load
/// gives no second writer. The door the writer gave is then asked nothing:
/// a use is asked of the door only for a row the table holds in force, and
/// a table with no image holds none, so a use is answered "not known" as
/// every other question of a declared row is. The load holds that door
/// weakly, so nothing of the load keeps the writer from being dropped.
pub struct MobWorkDeclaredRowsWriter {
    mob_id: MobId,
    records: Arc<MobWorkRegisterRecords>,
}

impl Drop for MobWorkDeclaredRowsWriter {
    fn drop(&mut self) {
        self.records.forget_image();
    }
}

impl std::fmt::Debug for MobWorkDeclaredRowsWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MobWorkDeclaredRowsWriter")
            .field("mob_id", &self.mob_id)
            .finish_non_exhaustive()
    }
}

impl MobWorkDeclaredRowsWriter {
    /// Take the writer of `records`, through `handle`: once for a load.
    /// The handle's lane is read here and is not kept.
    pub(crate) fn take(
        mob_id: MobId,
        records: Arc<MobWorkRegisterRecords>,
        handle: &crate::MobHandle,
    ) -> Result<Self, MobWorkRegisterHostError> {
        if !handle.on_the_hosts_lane() {
            return Err(MobWorkRegisterHostError::NotTheHost);
        }
        if records.writer_taken.swap(true, Ordering::AcqRel) {
            return Err(MobWorkRegisterHostError::WriterTaken);
        }
        Ok(Self { mob_id, records })
    }

    /// The mob whose table this writes.
    pub fn mob_id(&self) -> &MobId {
        &self.mob_id
    }

    /// Bring this mob's table to `image`: the whole table is exchanged for
    /// what the image states of this mob, the rows it holds, each under
    /// the seat as recorded, and the rows it leaves out, each with the
    /// machine's reason. Where `image` states no rows, the table holds no
    /// image afterwards and the mob answers "not known" from it.
    ///
    /// One exchange puts a row in that the table lacked and takes a row
    /// out that the image does not hold, so the table is the image after
    /// every call that is taken, whatever it held before. The rows of
    /// other mobs in the image are not read.
    ///
    /// An image OLDER than the one the table holds
    /// ([`meerkat::WorkDeclaredImage::order`]) changes nothing: a host
    /// whose tasks bring images out of their order cannot put a row back
    /// that a later image took out. The same image again is taken.
    ///
    /// The call is synchronous and short: it waits for the table's write
    /// side, which a register commit in flight holds the read side of (a
    /// store's own wait inside that commit included), and for nothing
    /// else. The mob's roster and machine state are not read: a row for a
    /// seat that has ended is written like any other and gives nothing.
    ///
    /// # Errors
    /// [`MobWorkRegisterHostError::OlderImage`] for an image older than
    /// the table's. Nothing is written.
    pub fn bring_to(&self, image: &WorkDeclaredImage) -> Result<(), MobWorkRegisterHostError> {
        self.records.exchange(self.mob_id.as_str(), image)
    }

    /// Serve the uses of this mob's successions through `uses`: from now
    /// on a take-over's use of a succession of this load is asked of it
    /// ([`MobWorkSuccessionUses`], whose contract the door keeps). Until a
    /// host gives a door the load serves no use and no take-over is made
    /// on a succession of it, so a host that serves take-overs gives the
    /// door before it brings the first image. A door given again takes the
    /// place of the one before.
    ///
    /// The load keeps a weak reference: the host keeps `uses`, for the life
    /// of the load, beside this writer. A use call in flight keeps the door
    /// until that call ends: until then the door can still be asked and a
    /// writer it owns is not dropped, and its drop then runs on the task of
    /// the member that asked; a host that must end at once drops this
    /// writer itself. Once the host lets the door go and no use call holds
    /// it, the door is asked nothing and a use is answered "not known". A
    /// host that hands in a door it does not keep gets "not known" for
    /// every use, with no word at this call.
    pub fn serve_uses(&self, uses: &Arc<dyn MobWorkSuccessionUses>) {
        *self
            .records
            .uses
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::downgrade(uses));
    }
}

/// The answers of one mob for the responsibility register.
///
/// A host takes it from the mob's handle
/// ([`crate::MobHandle::work_register_host_facts`]) and installs it on the
/// register service a party of that mob uses
/// (`WorkRegisterService::with_host_facts`). Where the host asked for the
/// register tools on member surfaces
/// ([`crate::MobBuilder::with_member_work_register_tools`]) the mob runtime
/// installs it itself on every member's register service, unless the host
/// supplied others ([`crate::MobBuilder::with_work_register_host_facts`]).
///
/// It answers for its own mob only. A party that is no member of this mob
/// (a principal, a member of another mob, the other side of an exchange)
/// has no seat here, holds no grant here and succeeds nobody here. A seat
/// is read from the published machine state, which is always there. A
/// grant and a succession are read from the mob's table, and how a row of
/// it stands is ONE reading ([`Self::declared_row_standing`]): the grant
/// answer, the succession answer and the hold of a commit ask it for the
/// rows that answer their question and decide nothing beside it. The hold
/// can read nothing while the roster is being changed, and says so
/// ([`WorkOrderHoldAnswer::CouldNotHold`]).
#[derive(Clone)]
pub struct MobWorkRegisterHostFacts {
    /// The mob's answers about its members' seats, and their hold.
    members: MobWorkOrderHostFacts,
    records: Arc<MobWorkRegisterRecords>,
}

impl std::fmt::Debug for MobWorkRegisterHostFacts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MobWorkRegisterHostFacts")
            .field("mob_id", self.members.mob_id())
            .field("incarnation", &self.members.incarnation())
            .finish_non_exhaustive()
    }
}

impl MobWorkRegisterHostFacts {
    pub(crate) fn new(
        members: MobWorkOrderHostFacts,
        records: Arc<MobWorkRegisterRecords>,
    ) -> Self {
        Self { members, records }
    }

    /// The mob these answers are about.
    pub fn mob_id(&self) -> &MobId {
        self.members.mob_id()
    }

    /// The incarnation of that mob these answers are given for.
    pub fn incarnation(&self) -> meerkat_core::service::MobIncarnationId {
        self.members.incarnation()
    }

    /// The owner key and the pinned seat of `party`, where it is a member
    /// of this mob. `None` for any other party. Whether that seat is the
    /// one the mob seats the member in now is not read here.
    fn member_party<'a>(
        &self,
        party: &'a WorkOrderParty,
    ) -> Option<(&'a WorkOwnerKey, WorkMemberSeat)> {
        let key = party.owner_key()?;
        self.members.member_identity(key)?;
        Some((key, party.seat()?))
    }

    /// The seat this mob seats the member `key` in now: what a host reads
    /// before it declares a row for that member
    /// (`WorkDeclaredRows::declare`). The same read as
    /// [`WorkRegisterHostFacts::member_seat`], without a wait: `NotSeated`
    /// for a key of another mob, a key that is no mob member's, a retired
    /// member, a member whose retirement is under way, and a member this
    /// host cannot bind. Never "not known": the published machine state is
    /// always there.
    pub fn seat_now(&self, key: &WorkOwnerKey) -> WorkRegisterSeatAnswer {
        match self.members.standing(key).seat() {
            Some(seat) => WorkRegisterSeatAnswer::Seated(seat),
            None => WorkRegisterSeatAnswer::NotSeated,
        }
    }

    /// What this mob's own record says of the seat of `earlier`: the raw
    /// fact a host hands the declared rows machine with a succession that
    /// rests on the earlier seat's end
    /// (`WorkDeclaredSuccessionBasis::SeatEnded`, the `earlier_seat` of
    /// `WorkDeclaredRows::declare`), read in the step that declares. The
    /// machine decides on it; the host decides nothing.
    ///
    /// The end of a seat is known only of a member of this mob in a seat
    /// of this incarnation, from the mob's own record and never from the
    /// party's absence: `Ended` where the record says the seat ended,
    /// `Stands` where it is the member's seat, `CannotTell` for a seat
    /// this mob cannot tell about (a party that is no member of this mob,
    /// a seat of another incarnation, a generation the mob never placed),
    /// and `NotKnown` while the roster is being changed, when nothing was
    /// read.
    pub fn seat_end_fact(&self, earlier: &WorkOrderParty) -> WorkSeatEndFact {
        match (earlier.owner_key(), earlier.seat()) {
            (Some(key), Some(seat)) => self.members.seat_end_of(key, seat),
            _ => WorkSeatEndFact::CannotTell,
        }
    }

    /// How a row pinned to `member` stands in this load, where the table
    /// holds it as `placed`. THE one reading of a declared row's standing:
    /// [`Self::declared_row_standing`], the grant answer, the succession
    /// answer and the hold of a commit all ask it, and none reads the
    /// table and a seat by itself.
    ///
    /// Read in this order:
    ///
    /// 1. A party that is no member of this mob: not known here.
    /// 2. A launch that speaks for no composition answers no row as in
    ///    force (`CandidateLaunch`).
    /// 3. The row's seat is KNOWN to have ended (the mob's record says so,
    ///    or the mob seats the member in a seat of another incarnation of
    ///    the mob: two mobs do not stand under one id): `SeatEnded`,
    ///    whatever the table holds.
    /// 4. No image was brought to this load: not known.
    /// 5. The image names the row as USED: `Used`, the machine's own
    ///    reading.
    /// 6. The row's seat is the seat the mob seats its member in now: in
    ///    force where the image holds the row; not known where the image
    ///    leaves it out (a write of the record is open over it, or its
    ///    release is owed) and where it does not name the row.
    /// 7. Otherwise the seat neither stands nor is known to have ended:
    ///    not known while the roster is being changed and for a row the
    ///    image leaves out; `MemberNotSeated` where the mob seats no such
    ///    member now; not known where the mob seats the member in another
    ///    seat of this incarnation and its record does not say that the
    ///    row's seat ended.
    ///
    /// A row whose release is owed has no word of its own: its incarnation
    /// may stand. It reads `SeatEnded` where its seat is known to have
    /// ended (3) and not known otherwise (6, 7).
    fn standing_of(&self, member: &WorkOrderParty, placed: Placed) -> WorkRowRead {
        let Some((key, seat)) = self.member_party(member) else {
            return WorkRowRead::Unknown;
        };
        let speaks = self.members.speaks_for_its_composition();
        let now = self.members.standing(key).seat();
        // The positive seat answer already observes that generation. Do
        // not combine it with a second, later observation of its end.
        let end = (now != Some(seat)).then(|| self.members.seat_end_of(key, seat));
        WorkRowObservation {
            speaks,
            seated: now.is_some(),
            same_seat: now == Some(seat),
            other_incarnation: now.is_some_and(|now| now.mob_incarnation != seat.mob_incarnation),
            ended: end == Some(WorkSeatEndFact::Ended),
            end_unknown: end == Some(WorkSeatEndFact::NotKnown),
            place: match placed {
                Placed::NoImage => WorkImagePlace::NoImage,
                Placed::InImage => WorkImagePlace::Present,
                Placed::Absent => WorkImagePlace::Absent,
                Placed::LeftOut(WorkDeclaredLeftOut::Used) => WorkImagePlace::Used,
                Placed::LeftOut(_) => WorkImagePlace::Omitted,
            },
        }
        .read()
    }

    /// How `row` stands in this load of the mob. This is the one reading
    /// of a declared row's standing ([`MobWorkDeclaredRowStanding`]): a
    /// host's declare and withdraw doors, its read of the declared rows
    /// and its load ask it, and so do this mob's own register answers.
    ///
    /// A row declared for another mob is not known here. For a row of this
    /// mob the table is read once (is the row in the image, left out of it
    /// with a reason, or not named) and then the member's seat, in the
    /// order the standing's own reading states: a candidate launch, a seat
    /// known to have ended, no image, a used row, a seat that stands, and
    /// what is left.
    ///
    /// The answer is a reading, not a hold: it can differ at the next
    /// call. What a register input stands on is held at its commit
    /// ([`WorkRegisterHostFacts::commit_while_current`]).
    pub fn declared_row_standing(&self, row: &WorkDeclaredRow) -> MobWorkDeclaredRowStanding {
        if row.content.mob() != self.members.mob_id().as_str() {
            return MobWorkDeclaredRowStanding::NotKnown;
        }
        let table = self.records.read();
        let placed = table.place(row);
        match &row.content {
            WorkDeclaredContent::Grant(grant) => self.grant_standing(&table, grant, placed),
            _ => self.standing_of(row.content.member(), placed),
        }
        .into()
    }

    /// Use the same seat, grant and deadline checks for reads, answers and
    /// holds. An overlapping restricted declaration is ambiguous even if a
    /// broader legacy grant sorts first or the other row is in a write.
    fn grant_standing(
        &self,
        table: &Table,
        grant: &WorkDeclaredGrant,
        placed: Placed,
    ) -> WorkRowRead {
        let seat = self.standing_of(grant.holder(), placed);
        let conflict = table.named().is_some_and(|mut rows| {
            rows.any(|(row, _)| {
                matches!(&row.content, WorkDeclaredContent::Grant(other) if grant.conflicts_with(other))
            })
        });
        let deadline_reached = grant
            .terms()
            .and_then(meerkat::WorkDecisionTerms::deadline)
            .is_some_and(|end| chrono::Utc::now() >= end);
        seat.grant(conflict, deadline_reached)
    }

    /// The grant that answers the question, by the one standing: the
    /// first row, in the order of the grants' names, that is in force; not
    /// known where a row before it is not known (it may be the one that
    /// answers); `None` where every row that answers gives nothing, or the
    /// table names none.
    fn grant_in_force(
        &self,
        table: &Table,
        party: &WorkOrderParty,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
    ) -> Held<WorkDecisionGrant> {
        let Some(grants) = table.grants_for(party, work, scope) else {
            return match MobWorkDeclaredRowStanding::from(self.standing_of(party, Placed::NoImage))
            {
                MobWorkDeclaredRowStanding::NotInForce(_) => Held::No,
                _ => Held::NotKnown,
            };
        };
        for (grant, generation, placed) in grants {
            let read = self.grant_standing(table, grant, placed);
            match read.choice(WorkDeclaredRowKind::Grant, false) {
                WorkRowChoice::Select => {
                    return match answered_grant(grant, generation) {
                        Some(grant) => Held::Yes(grant),
                        None => Held::NotKnown,
                    };
                }
                WorkRowChoice::Skip => {}
                WorkRowChoice::StopUnknown
                | WorkRowChoice::RememberUnknown
                | WorkRowChoice::RememberUsed => return Held::NotKnown,
            }
        }
        Held::No
    }

    /// How the succession rows that answer the question stand, by the one
    /// standing: the row that is in force, with its generation; not known
    /// where a row that answers is not known (it may be the one in force);
    /// the row a take-over used, with its generation, where none is in
    /// force or not known; and "no" where every row that answers gives
    /// nothing otherwise, or the table names none.
    fn succession_standing(
        &self,
        table: &Table,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
    ) -> SuccessionStanding {
        let Some(successions) = table.successions_of(work, earlier, later) else {
            return match MobWorkDeclaredRowStanding::from(self.standing_of(later, Placed::NoImage))
            {
                MobWorkDeclaredRowStanding::NotInForce(_) => SuccessionStanding::No,
                _ => SuccessionStanding::NotKnown,
            };
        };
        let mut answer = SuccessionStanding::No;
        for (generation, placed) in successions {
            let read = self.standing_of(later, placed);
            let unknown = matches!(answer, SuccessionStanding::NotKnown);
            match read.choice(WorkDeclaredRowKind::Succession, unknown) {
                WorkRowChoice::Select => return SuccessionStanding::InForce(generation),
                WorkRowChoice::StopUnknown => return SuccessionStanding::NotKnown,
                WorkRowChoice::RememberUnknown => answer = SuccessionStanding::NotKnown,
                WorkRowChoice::RememberUsed => answer = SuccessionStanding::Used(generation),
                WorkRowChoice::Skip => {}
            }
        }
        answer
    }

    /// What a use of the succession is asked with: the slot of the row of
    /// this load's table that is exactly the succession at `generation`,
    /// and the host's door. Or the answer the mob gives without asking the
    /// door, which writes nothing:
    ///
    /// - "not served" in a launch that speaks for no composition and in a
    ///   load whose host gave no door;
    /// - "not known" where the host gave a door that can no longer be
    ///   reached, and where the row's standing is not known (no image, or
    ///   the image leaves the row out for a write that is open over it);
    /// - refused as used where the image names the row as used;
    /// - refused as no such row where `later` is no member of this mob,
    ///   where the table names no such row at that generation, and where
    ///   the row gives nothing because its seat does not stand.
    ///
    /// The table is read and let go here: nothing of the mob is held while
    /// the door is asked.
    fn use_to_ask(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
        generation: u64,
    ) -> Result<(WorkDeclaredSlot, Arc<dyn MobWorkSuccessionUses>), WorkSuccessionUseAnswer> {
        use MobWorkDeclaredRowNotInForce as Reason;
        use MobWorkDeclaredRowStanding as Standing;
        use WorkSuccessionUseAnswer as Answer;
        use WorkSuccessionUseRefusal as Refusal;

        if self.member_party(later).is_none() {
            return Err(Answer::Refused(Refusal::NoSuchRow));
        }
        if !self.members.speaks_for_its_composition() {
            return Err(Answer::NotServed);
        }
        let uses = match self.records.door() {
            Door::NotGiven => return Err(Answer::NotServed),
            Door::Gone => return Err(Answer::NotKnown),
            Door::There(uses) => uses,
        };
        let table = self.records.read();
        let Some(mut named) = table.named() else {
            return Err(
                match MobWorkDeclaredRowStanding::from(self.standing_of(later, Placed::NoImage)) {
                    Standing::NotInForce(_) => Answer::Refused(Refusal::NoSuchRow),
                    _ => Answer::NotKnown,
                },
            );
        };
        let asked = named.find(|(row, _)| {
            row.generation == generation
                && matches!(
                    &row.content,
                    WorkDeclaredContent::Succession(succession)
                        if succession.work() == work
                            && succession.earlier() == earlier
                            && succession.later() == later
                )
        });
        let Some((row, placed)) = asked else {
            return Err(Answer::Refused(Refusal::NoSuchRow));
        };
        match Standing::from(self.standing_of(later, placed)) {
            Standing::InForce => {}
            Standing::NotKnown => return Err(Answer::NotKnown),
            Standing::NotInForce(Reason::Used) => {
                return Err(Answer::Refused(Refusal::AlreadyUsed));
            }
            Standing::NotInForce(_) => return Err(Answer::Refused(Refusal::NoSuchRow)),
        }
        match row.content.slot() {
            Ok(slot) => Ok((slot, uses)),
            Err(_) => Err(Answer::NotKnown),
        }
    }

    /// Whether this load's table names the succession as used at exactly
    /// `generation`, with the later party's seat standing as the standing
    /// reads it.
    fn names_as_used(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
        generation: u64,
    ) -> bool {
        let table = self.records.read();
        matches!(
            self.succession_standing(&table, work, earlier, later),
            SuccessionStanding::Used(used) if WorkRowRead::Used.confirms_use(used, generation)
        )
    }
}

/// How the succession rows that answer one question stand.
enum SuccessionStanding {
    /// What the answer stands on could not be read.
    NotKnown,
    /// No row that answers is in force, and none is used.
    No,
    /// The row of this generation is in force.
    InForce(u64),
    /// A take-over used the row of this generation.
    Used(u64),
}

/// What the table and the one standing answer about one question.
enum Held<T> {
    /// What the answer stands on could not be read.
    NotKnown,
    /// No row that answers is in force.
    No,
    /// This row is in force.
    Yes(T),
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl WorkRegisterHostFacts for MobWorkRegisterHostFacts {
    /// The seat this mob seats the member `key` in now, as it answers for
    /// work orders ([`meerkat::WorkOrderHostFacts::member_seat`] of
    /// [`crate::MobWorkOrderHostFacts`]): `NotSeated` for a key of another
    /// mob, a key that is no mob member's, a retired member, a member
    /// whose retirement is under way, and a member this host cannot bind.
    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkRegisterSeatAnswer {
        self.seat_now(key)
    }

    /// `Granted` where a row of the mob's table is a grant held by exactly
    /// `party` (the member in the seat it sat in when the host declared
    /// it), is for exactly `work`, covers `scope`, and stands in force by
    /// the one standing ([`MobWorkRegisterHostFacts::declared_row_standing`]).
    /// The grant's reference is the row's (the declaration's name, `@` and
    /// the row's generation, so a grant withdrawn and declared again under
    /// its name is another grant) and its source is the host's declaration
    /// of that name. Where several rows cover the question, the first in
    /// the order of their names is answered: a covering declaration made
    /// later under an earlier name changes the answer, so a ruling in
    /// flight on the other one writes nothing and later rulings record the
    /// new reference.
    ///
    /// `NotGranted` where the party holds nothing whatever the record
    /// holds (a party that is no member of this mob, every party in a
    /// launch that speaks for no composition, a seat known to have ended),
    /// and where the table names no row that answers or every such row
    /// gives nothing.
    ///
    /// `NotKnown` where the standing is not known: no image was brought to
    /// this load, or a row that answers is left out of the image because a
    /// write of the record is open over it (it may be the grant, or may no
    /// longer be). The input writes nothing and can be made again; it is
    /// never refused as "not granted" on a reading that was not made.
    async fn decision_grant(
        &self,
        party: &WorkOrderParty,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
    ) -> WorkDecisionGrantAnswer {
        if self.member_party(party).is_none() {
            return WorkDecisionGrantAnswer::NotGranted;
        }
        let table = self.records.read();
        match self.grant_in_force(&table, party, work, scope) {
            Held::Yes(grant) => WorkDecisionGrantAnswer::Granted(grant),
            Held::No => WorkDecisionGrantAnswer::NotGranted,
            Held::NotKnown => WorkDecisionGrantAnswer::NotKnown,
        }
    }

    /// `Succeeds`, with the row's generation, only where a row of the
    /// mob's table is exactly this succession (the work, the earlier
    /// party, the later party in its seat) and stands in force by the one
    /// standing. A later seat of the same member name without such a row
    /// does not succeed.
    ///
    /// `Used`, with the row's generation, where the image names that row
    /// as used by a take-over and no row of the succession is in force:
    /// the register reads from its own record whether the take-over that
    /// use was written for was made.
    ///
    /// `DoesNotSucceed` where `later` is no member of this mob, in a
    /// launch that speaks for no composition, where its seat is known to
    /// have ended, and where the table names no such row. `NotKnown` where
    /// the standing is not known: no image was brought to this load, or
    /// the row is left out of the image because a write of the record is
    /// open over it or its release is owed.
    async fn succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
    ) -> WorkSuccessionAnswer {
        if self.member_party(later).is_none() {
            return WorkSuccessionAnswer::DoesNotSucceed;
        }
        let table = self.records.read();
        match self.succession_standing(&table, work, earlier, later) {
            SuccessionStanding::InForce(generation) => {
                WorkSuccessionAnswer::Succeeds { generation }
            }
            SuccessionStanding::Used(generation) => WorkSuccessionAnswer::Used { generation },
            SuccessionStanding::No => WorkSuccessionAnswer::DoesNotSucceed,
            SuccessionStanding::NotKnown => WorkSuccessionAnswer::NotKnown,
        }
    }

    /// The use of a succession, served through the host's door
    /// ([`MobWorkSuccessionUses`]). The mob writes nothing: it finds the
    /// row of its own table that is exactly this succession at
    /// `generation`, reads how it stands by the one standing, and hands
    /// the door that row's slot and generation. The host's record decides.
    ///
    /// Without asking the door, and with nothing written: `NotServed` in a
    /// launch that speaks for no composition and in a load whose host gave
    /// no door; `NotKnown` where the host gave a door the load can no
    /// longer reach and where the row's standing is not known;
    /// `Refused` as used where the image names the row as used; `Refused`
    /// as no such row where `later` is no member of this mob, where the
    /// table names no such row at that generation, and where the row's
    /// seat does not stand.
    ///
    /// The door's `Written` is answered only where this load's table then
    /// names the row as used at that generation, which the door's contract
    /// brings about before it answers. Where it does not, the mob cannot
    /// say that the use stands for this load, and answers `NotKnown`: the
    /// same input is made again and meets the used row.
    ///
    /// The member's task is the lane. The table is read and let go before
    /// the door is asked, so the mob holds nothing while it waits, and the
    /// mob's actor is not on the path.
    async fn use_succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
        generation: u64,
    ) -> WorkSuccessionUseAnswer {
        let (slot, uses) = match self.use_to_ask(work, earlier, later, generation) {
            Ok(asked) => asked,
            Err(answer) => return answer,
        };
        let answer = uses.use_succession(&slot, generation).await;
        if answer == WorkSuccessionUseAnswer::Written
            && !self.names_as_used(work, earlier, later, generation)
        {
            return WorkSuccessionUseAnswer::NotKnown;
        }
        answer
    }

    /// The hold of a register input's commit: `commit` runs once, only
    /// while this mob still gives every one of `answers`.
    ///
    /// What is read again, and under which guard:
    ///
    /// - a grant and a succession, by the same reading that answered them
    ///   (the table under its read side, and the one standing): the grant
    ///   that answers must be the grant given, and the succession must
    ///   stand as USED at the generation given, since a take-over is
    ///   committed only after its use was written. A row the image no
    ///   longer names (withdrawn, replaced, gone with its mob), a grant
    ///   declared again (another generation, so another reference) or
    ///   made again under another name, a succession recorded again, and
    ///   a succession that is in force and not used, are not current.
    ///   Where the reading is not known now (no
    ///   image, or a write of the record open over the row) nothing is
    ///   committed and the answer is [`WorkOrderHoldAnswer::CouldNotHold`]:
    ///   the caller reads `authority_not_known` and makes the same input
    ///   again;
    /// - every seat an answer stands on (a member's seat, the seat of the
    ///   party a grant was answered for, the seat of the later party of a
    ///   succession), in the mob's hold of standing seats
    ///   ([`crate::MobWorkOrderHostFacts::commit_while_member_answers`]):
    ///   the published machine state under its borrow and the roster under
    ///   its read side.
    ///
    /// Lock order, always and only this one: the table's read side, then
    /// the machine-state borrow, then the roster's read side for each
    /// seat, then `commit`. The one writer of the table
    /// ([`MobWorkDeclaredRowsWriter::bring_to`]) takes its write side
    /// alone, holding nothing else, so a host's write waits for a commit
    /// in flight and for nothing more. Everything here is one synchronous
    /// section; `commit` must not call back into the register or the
    /// WorkGraph store, must not bring this mob's table to an image, and
    /// must not wait for this mob. The roster's read side is only tried:
    /// while the roster is being changed nothing is committed and the
    /// answer is [`WorkOrderHoldAnswer::CouldNotHold`].
    ///
    /// Not current, with nothing held: no answer at all, an answer about a
    /// party that is no member of this mob, and a kind of answer this mob
    /// never gave.
    fn commit_while_current(
        &self,
        answers: &[WorkRegisterHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        let table = self.records.read();
        let mut seats: Vec<(&WorkOwnerKey, WorkMemberSeat)> = Vec::with_capacity(answers.len());
        for answer in answers {
            match answer {
                WorkRegisterHostAnswer::Seat { key, seat, .. } => seats.push((key, *seat)),
                WorkRegisterHostAnswer::Grant {
                    party,
                    work,
                    scope,
                    grant,
                    ..
                } => {
                    let Some((key, seat)) = self.member_party(party) else {
                        return WorkOrderHoldAnswer::NotCurrent;
                    };
                    match self.grant_in_force(&table, party, work, scope) {
                        Held::Yes(current) if current == *grant => {}
                        Held::NotKnown => return WorkOrderHoldAnswer::CouldNotHold,
                        _ => return WorkOrderHoldAnswer::NotCurrent,
                    }
                    seats.push((key, seat));
                }
                WorkRegisterHostAnswer::Succession {
                    work,
                    earlier,
                    later,
                    generation,
                    ..
                } => {
                    let Some((key, seat)) = self.member_party(later) else {
                        return WorkOrderHoldAnswer::NotCurrent;
                    };
                    match self.succession_standing(&table, work, earlier, later) {
                        SuccessionStanding::Used(current)
                            if WorkRowRead::Used.confirms_use(current, *generation) => {}
                        SuccessionStanding::NotKnown => return WorkOrderHoldAnswer::CouldNotHold,
                        _ => return WorkOrderHoldAnswer::NotCurrent,
                    }
                    seats.push((key, seat));
                }
                _ => return WorkOrderHoldAnswer::NotCurrent,
            }
        }
        let standing: Vec<MobWorkOrderMemberAnswer<'_>> = seats
            .iter()
            .map(|(key, seat)| MobWorkOrderMemberAnswer::seat(key, Some(*seat)))
            .collect();
        // An empty hold is not current there.
        let held = self.members.commit_while_member_answers(&standing, commit);
        drop(table);
        held
    }
}

/// How a host supplies the register answers each member's register service
/// asks ([`crate::MobBuilder::with_work_register_host_facts`]): it is
/// handed the mob's own answers and returns the ones the mob installs.
pub type WorkRegisterHostFactsSupply =
    Arc<dyn Fn(MobWorkRegisterHostFacts) -> Arc<dyn WorkRegisterHostFacts> + Send + Sync>;

/// The answers a mob installs on the member register services it builds:
/// what the host's `supply` makes of the mob's `own`, or `own` as they are.
pub(crate) fn supplied_host_facts(
    supply: Option<&WorkRegisterHostFactsSupply>,
    own: MobWorkRegisterHostFacts,
) -> Arc<dyn WorkRegisterHostFacts> {
    match supply {
        Some(supply) => supply(own),
        None => Arc::new(own),
    }
}

#[cfg(feature = "runtime-adapter")]
pub(crate) type MemberDecisionSelector = Arc<
    dyn Fn(
            &WorkOwnerKey,
            &meerkat_core::SessionId,
            &meerkat_core::lifecycle::InputId,
        ) -> Option<(WorkItemId, meerkat::WorkDecisionTopic)>
        + Send
        + Sync,
>;

/// A member's register and the two independent ways to make it available.
#[derive(Clone)]
pub(crate) struct MemberWorkRegisterTools {
    pub(crate) offer_tools: bool,
    #[cfg(feature = "runtime-adapter")]
    pub(crate) select: Option<MemberDecisionSelector>,
    pub(crate) store: Arc<dyn meerkat::WorkRegisterStore>,
    pub(crate) facts: Arc<dyn WorkRegisterHostFacts>,
}

impl MemberWorkRegisterTools {
    /// The register service of the member whose WorkGraph service is
    /// `graph`: over the host's register store, with the answers, and bound
    /// to the actor `graph` is bound to. On a build left unbound the
    /// service stays unbound, and every register tool is refused
    /// (`actor_required`).
    pub(crate) fn member_service(
        &self,
        graph: &meerkat::WorkGraphService,
    ) -> meerkat::WorkRegisterService {
        let service = meerkat::WorkRegisterService::new(graph.clone(), Arc::clone(&self.store))
            .with_host_facts(Arc::clone(&self.facts));
        match graph.bound_actor() {
            Some(actor) => service.bound_to(actor.clone()),
            None => service,
        }
    }
}

/// Pinned to the member seat this executor was built for. Never resolve a
/// new seat from the name of a member whose session has gone away.
#[cfg(feature = "runtime-adapter")]
pub(crate) struct MemberDecisionDigest {
    pub(crate) actor: meerkat::WorkActor,
    pub(crate) register: MemberWorkRegisterTools,
}

#[cfg(feature = "runtime-adapter")]
impl MemberDecisionDigest {
    pub(crate) async fn current(
        &self,
        graph: &meerkat::WorkGraphService,
        session: &meerkat_core::SessionId,
        input: &meerkat_core::lifecycle::InputId,
    ) -> Option<meerkat_core::lifecycle::TurnRequestContext> {
        let member = self.actor.owner_key()?;
        let seat = self.actor.party().seat()?;
        let select = self.register.select.as_ref()?;
        let action = select(member, session, input)?;
        // Resolve audiences as this member, even if the host built the
        // executor with a graph which has broader access.
        let reader = graph
            .for_caller_in_session(member.clone(), session)
            .await
            .ok()?
            .bound_to(self.actor.clone());
        if reader.audience_membership_unreadable() {
            return None;
        }
        let (work, topic) = &action;
        let snapshot = self
            .register
            .member_service(&reader)
            .readback_for_work_in_seat(work)
            .await
            .ok()?;
        snapshot.operative_for_action(work, topic).next()?;
        let context = snapshot.decision_digest_for_action(work, topic).ok()?;
        // The host or the roster may have changed while the store was read.
        if graph.audience_membership_installed() {
            let current = graph
                .for_caller_in_session(member.clone(), session)
                .await
                .ok()?;
            if current.audience_membership_unreadable()
                || current.audience_grant() != reader.audience_grant()
            {
                return None;
            }
        }
        if self.register.facts.member_seat(member).await != WorkRegisterSeatAnswer::Seated(seat)
            || select(member, session, input)? != action
        {
            return None;
        }
        Some(context)
    }
}

/// The register service each member build received, in build order, for
/// the rows: a build's tool surface is type-erased and the surface does not
/// hand its register service out. Test builds only.
#[cfg(test)]
pub(crate) mod test_observation {
    use std::sync::{Mutex, PoisonError};

    type MemberRegister = (String, String, meerkat::WorkRegisterService);

    static MEMBER_REGISTERS: Mutex<Vec<MemberRegister>> = Mutex::new(Vec::new());

    pub(crate) fn record(mob_id: &str, member: &str, service: &meerkat::WorkRegisterService) {
        MEMBER_REGISTERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((mob_id.to_string(), member.to_string(), service.clone()));
    }

    /// The register service each build of `member` in mob `mob_id`
    /// received, in build order.
    pub(crate) fn registers_of(mob_id: &str, member: &str) -> Vec<meerkat::WorkRegisterService> {
        MEMBER_REGISTERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(mob, name, _)| mob == mob_id && name == member)
            .map(|(_, _, service)| service.clone())
            .collect()
    }
}
