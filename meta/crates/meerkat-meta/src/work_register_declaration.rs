//! The host's durable record of the two host facts of the responsibility
//! register: a decision grant the host declared, and a succession the host
//! recorded.
//!
//! A mob answers the register's questions about its members from a table it
//! keeps in memory for one load (`meerkat_mob::MobWorkRegisterHostFacts`).
//! That table is the image of a record the mob's HOST keeps, and only the
//! host's one writer of the load brings it there
//! (`meerkat_mob::MobWorkDeclaredRowsWriter`). This module is what a Meta
//! host keeps: one realm document of the host
//! ([`PersistentMetadataStore::realm_document`]), the host's own, filed
//! under no mob's id, with a row for each grant and each succession that an
//! operator's request on the host's door put on record.
//!
//! # Who decides
//!
//! Which rows the record holds and at which generation, what a declaration,
//! a withdrawal and a release with a mob do to it, how a write of it ends,
//! which releases are owed and which rows a load answers from is decided by
//! the declared rows machine ([`meerkat::WorkDeclaredRows`]) and nowhere
//! here. This module reads and writes the stored document, reads the mobs'
//! raw facts (a member's seat, a seat's end, what stands under a mob's id),
//! hands them to the machine, and brings every load it holds a writer for
//! to each image the machine states. It keeps ONE machine value for the
//! launch: the releases that are owed and the order of the images live in
//! that value.
//!
//! # What a row is
//!
//! A grant row says: this member of this mob, IN THIS SEAT, decides about
//! these topics for this one work item. A succession row says: for this one
//! work item, this later member IN THIS SEAT succeeds this earlier party. A
//! seat is the mob's incarnation and the member's generation in it. Both
//! rows are stored as plain parts (strings and numbers) and are built into
//! the register's typed rows when the record is read. A stored row that
//! builds no typed row makes the whole document one this release does not
//! read: what such a document means is not known, so no part of it is read
//! as if the rest were not there.
//!
//! # No permission from a name
//!
//! Nothing here is written by a member's tool call, and nothing is derived
//! from a name an agent supplies. A row is written by a request on the
//! host's door, and it pins the seat the mob gave the named member at that
//! request. A later seat of the same member name is another party: it holds
//! nothing by the row.
//!
//! # A restart is not a grant
//!
//! A load of a mob begins with no image and answers "not known" until the
//! host has read its record and brought the image
//! ([`WorkRegisterDeclarations::bring_load`]). A row gives something only
//! while the seat it is pinned to is the seat the mob seats its member in:
//! a row whose member was placed again is in the record and in force for
//! nobody, until an operator declares for the seat the member holds now,
//! under a new generation. A load writes nothing to the record, with one
//! exception: the rows of an incarnation of a mob that has ended leave it
//! (below).
//!
//! # The order of every call
//!
//! Every call enters one function ([`Inner::enter`]): it reads whether the
//! launch speaks, reads the stored record, hands both to the machine, asks
//! the releases that are owed, and only then brings the loads to the image
//! of that read and takes the call's own input. The whole of it, from the
//! read of the record to the end of a write's store call, runs on a task of
//! its own that holds this record's one lock: a caller that is dropped
//! while it waits leaves it to run to its end, so no second call reads the
//! record while a write's store call may still commit. A write whose end is
//! not known is followed, in the same section, by one more read of the
//! record: where that read is taken as the record, the loads then answer by
//! what the record holds and not by the open write, while the call itself
//! still answers that its write's end is not known.
//!
//! # Rows of a mob that has ended
//!
//! A release takes the rows of an ended incarnation of a mob out of the
//! record. Whether a mob stands under the id, and in which incarnation, is
//! read from the host's own records without loading a mob
//! ([`HostedMobStandings`]). Where that cannot be read the rows stay: the
//! release is owed, the rows are in no load's image, and the release is
//! asked again at the next call that can read what stands. At the first
//! read of a run the same question is asked for every mob and incarnation
//! the record's rows name, before that call brings the loads to the image
//! of its read: an owed release does not outlive the process, the rows do.
//!
//! # The use of a succession
//!
//! A take-over uses the succession it stands on before it is made: the
//! register asks the mob, and the mob, which keeps no record, asks its host
//! through a door the host gave the load (`meerkat_mob::MobWorkSuccessionUses`).
//! This module gives every load it takes the writer of such a door, in the
//! same step and before the first image. A use is one more call of the one
//! function: the record is read, the machine decides, the write that marks
//! the row as used is made in the section that owns the record, and the
//! loads are brought to the image that leaves the used row out before the
//! door answers "written". This record keeps each load's door beside the
//! load's writer, for as long as it writes the load. The door itself owns
//! nothing: it reaches this record by a weak reference and names its load
//! by the mob's id and incarnation, so nothing is kept alive through it.
//!
//! # The reference a ruling records
//!
//! A grant is answered under the operator's name with the generation of
//! its row (`name@generation`): the document's revision at the write that
//! made the row. A name declared again, for another member or for the same
//! member's new seat, is another generation, so two authorities never share
//! the reference a ruling keeps. A name the door admits is at most
//! [`MAX_GRANT_NAME_BYTES`] bytes and holds no `@`: narrower than the
//! reference's own format, so every name the door admits has a reference
//! at every generation.
//!
//! # Whether the launch speaks
//!
//! Whether a launch speaks for its composition is the fact the machine of
//! the launch's own mob holds. It is read through that mob's handle once
//! in every call, handed to the declared rows machine with that call's
//! read of the record, and kept nowhere here. A launch that was read not
//! to speak (a candidate) changes no row and is stated an image of no row.
//! A reading that was not made, the mob's refusal of it included, is not
//! "does not speak": nothing is changed, no image is stated, and the next
//! call reads again.
//!
//! The crate exports none of this module.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Weak};

use meerkat::{
    WorkDecisionScope, WorkDecisionTerms, WorkDecisionTopic, WorkDeclaration, WorkDeclaredContent,
    WorkDeclaredDeclareAnswer, WorkDeclaredGrant, WorkDeclaredImage, WorkDeclaredMobStanding,
    WorkDeclaredRecord, WorkDeclaredRecordAnswer, WorkDeclaredRecordRead,
    WorkDeclaredReleaseAnswer, WorkDeclaredRow, WorkDeclaredRows, WorkDeclaredRowsFault,
    WorkDeclaredRowsRefusal, WorkDeclaredSlot, WorkDeclaredSpeaking, WorkDeclaredSuccession,
    WorkDeclaredSuccessionBasis, WorkDeclaredUseAnswer, WorkDeclaredWithdrawAnswer,
    WorkDeclaredWrite, WorkDeclaredWriteOutcome, WorkGrantRef, WorkItemId, WorkMemberSeat,
    WorkOrderParty, WorkOwnerKey, WorkOwnerKind, WorkSeatEndFact, WorkSuccessionUseAnswer,
};
use meerkat_core::service::MobIncarnationId;
use meerkat_mob::{
    AgentIdentity, MobError, MobHandle, MobId, MobWorkDeclaredRowNotInForce,
    MobWorkDeclaredRowStanding, MobWorkDeclaredRowsWriter, MobWorkRegisterHostError,
    MobWorkRegisterHostFacts, MobWorkSuccessionUses,
};
use serde::{Deserialize, Serialize};

use crate::mob_composition_manifest::CompositionAuthority;
use crate::runtime::{PersistentMetadataStore, RecordRetention};

/// The realm document the record is kept in.
pub(crate) const DECLARED_DOCUMENT: &str = "work-register/declared";

/// The format of the stored document. A release reads only the formats it
/// knows, and within a format only the members it writes: a document of
/// another format, or with a member this release does not know, declares
/// nothing and is left as it is.
const DOCUMENT_FORMAT: u32 = 1;

/// At most this many grant rows in the record, over all the host's mobs.
pub(crate) const MAX_DECLARED_GRANTS: usize = 256;

/// At most this many succession rows in the record, over all the host's
/// mobs.
pub(crate) const MAX_RECORDED_SUCCESSIONS: usize = 256;

// The declared rows machine is opened with ONE limit for the rows of a
// kind; the two kinds have the same.
const _: () = assert!(MAX_DECLARED_GRANTS == MAX_RECORDED_SUCCESSIONS);

/// At most this many bytes in an operator's name for a grant.
pub(crate) const MAX_GRANT_NAME_BYTES: usize = 200;

// Every name the door admits is a name the reference's own format takes,
// at every generation.
const _: () = assert!(MAX_GRANT_NAME_BYTES <= meerkat::WORK_DECLARED_GRANT_NAME_MAX_BYTES);

/// How often one call reads the record again because a release it asked
/// first wrote the record. A release that wrote leaves nothing owed for
/// its rows, so the second read is the last in every run this module can
/// make; the bound says so instead of a loop without one.
const ENTER_READS: usize = 4;

/// A seat as the record holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredSeat {
    /// The incarnation of the mob.
    pub(crate) mob_incarnation: MobIncarnationId,
    /// The member's generation in it.
    pub(crate) member_generation: u64,
}

impl StoredSeat {
    const fn of(seat: WorkMemberSeat) -> Self {
        Self {
            mob_incarnation: seat.mob_incarnation,
            member_generation: seat.member_generation,
        }
    }

    const fn seat(self) -> WorkMemberSeat {
        WorkMemberSeat::new(self.mob_incarnation, self.member_generation)
    }
}

/// A party as the record holds it: the owner key's two parts, and the seat
/// of a mob member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredParty {
    /// The owner key's kind, in its wire word.
    pub(crate) owner_kind: String,
    /// The owner key's id.
    pub(crate) owner_id: String,
    /// The seat of a mob member; absent for an owner that is no mob member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) seat: Option<StoredSeat>,
}

impl StoredParty {
    /// The parts of `party`. `None` for a party that is no owner of this
    /// graph (the other side of an exchange).
    fn of(party: &WorkOrderParty) -> Option<Self> {
        let key = party.owner_key()?;
        Some(Self {
            owner_kind: key.kind.as_str().to_string(),
            owner_id: key.id.clone(),
            seat: party.seat().map(StoredSeat::of),
        })
    }

    /// The party these parts name, built by the party's own constructors.
    fn party(&self) -> Result<WorkOrderParty, String> {
        let kind: WorkOwnerKind =
            serde_json::from_value(serde_json::Value::String(self.owner_kind.clone()))
                .map_err(|_| format!("`{}` is no owner kind", self.owner_kind))?;
        let key = WorkOwnerKey::new(kind, self.owner_id.clone()).map_err(|e| e.to_string())?;
        match self.seat {
            Some(seat) => WorkOrderParty::mob_member(key, seat.seat()),
            None => WorkOrderParty::local(key),
        }
        .map_err(|e| e.to_string())
    }
}

/// One declared grant, as the record holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredGrant {
    /// The mob the grant is declared on.
    pub(crate) mob: String,
    /// The operator's name for the grant, one per mob.
    pub(crate) name: String,
    /// The document's revision at the write that declared this authority.
    pub(crate) generation: u64,
    /// The member that decides.
    pub(crate) member: String,
    /// The seat the member held when the grant was declared.
    pub(crate) seat: StoredSeat,
    /// The work item the grant is for.
    pub(crate) work: String,
    /// What the member may decide about.
    pub(crate) topics: Vec<String>,
    /// Absent on legacy grants. The document roundtrip rejects any
    /// member an older reader cannot preserve, including these terms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) terms: Option<Box<WorkDecisionTerms>>,
    /// When it was declared (RFC 3339, UTC).
    pub(crate) declared_at: String,
}

/// Why the host recorded a succession, as the record holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StoredBasis {
    /// The earlier party's seat has ended, on the mob's own record.
    SeatEnded,
    /// The host moved the work.
    WorkMoved,
}

impl StoredBasis {
    const fn basis(self) -> WorkDeclaredSuccessionBasis {
        match self {
            Self::SeatEnded => WorkDeclaredSuccessionBasis::SeatEnded,
            Self::WorkMoved => WorkDeclaredSuccessionBasis::WorkMoved,
        }
    }

    /// The wire word.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::SeatEnded => "seat_ended",
            Self::WorkMoved => "work_moved",
        }
    }

    /// The basis `word` names.
    pub(crate) fn from_word(word: &str) -> Option<Self> {
        match word {
            "seat_ended" => Some(Self::SeatEnded),
            "work_moved" => Some(Self::WorkMoved),
            _ => None,
        }
    }
}

/// One recorded succession, as the record holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredSuccession {
    /// The mob the succession is recorded on.
    pub(crate) mob: String,
    /// The work item.
    pub(crate) work: String,
    /// The earlier responsible party, exactly as the register holds it.
    pub(crate) earlier: StoredParty,
    /// The member that succeeds it.
    pub(crate) later_member: String,
    /// The seat that member held when the succession was recorded.
    pub(crate) later_seat: StoredSeat,
    /// Why the host recorded it.
    pub(crate) basis: StoredBasis,
    /// The document's revision at the write that recorded it.
    pub(crate) generation: u64,
    /// Whether a take-over used the row. Always written. A used row stays
    /// on record until it is withdrawn, recorded again or released: a new
    /// take-over is not made on it, and the take-over its use was written
    /// for is held on it.
    pub(crate) used: bool,
    /// When it was recorded (RFC 3339, UTC).
    pub(crate) recorded_at: String,
}

/// The stored document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredDocument {
    format: u32,
    /// Moved by every write that changes a row.
    revision: u64,
    grants: Vec<StoredGrant>,
    successions: Vec<StoredSuccession>,
}

/// The first thing in `document` that `written` does not hold, where
/// `written` is what this release writes for what it read from `document`:
/// a member it does not know, a null where it writes no member, an element
/// of a list past the ones it writes, or a value of another kind than the
/// one it writes there. A member the document leaves out is not one.
fn not_written(
    document: &serde_json::Value,
    written: &serde_json::Value,
    place: &str,
) -> Option<String> {
    use serde_json::Value;
    match (document, written) {
        (Value::Object(document), Value::Object(written)) => {
            document.iter().find_map(|(name, value)| {
                let place = if place.is_empty() {
                    name.clone()
                } else {
                    format!("{place}.{name}")
                };
                match written.get(name) {
                    None if value.is_null() => Some(format!(
                        "a null where this release writes no member ({place})"
                    )),
                    None => Some(format!("a member this release does not know ({place})")),
                    Some(written) => not_written(value, written, &place),
                }
            })
        }
        (Value::Array(document), Value::Array(written)) => document
            .iter()
            .zip(written)
            .enumerate()
            .find_map(|(index, (value, written))| {
                not_written(value, written, &format!("{place}[{index}]"))
            })
            .or_else(|| {
                (document.len() > written.len()).then(|| {
                    format!(
                        "an element this release does not write ({place}[{}])",
                        written.len()
                    )
                })
            }),
        (Value::Object(_) | Value::Array(_), _) | (_, Value::Object(_) | Value::Array(_)) => Some(
            format!("a value of a kind this release does not write ({place})"),
        ),
        _ => None,
    }
}

/// The stored form of `document`.
fn encode(document: &StoredDocument) -> Result<String, String> {
    serde_json::to_string(document).map_err(|error| error.to_string())
}

/// The document a stored text holds. It refuses another format, a member
/// this release does not know, and more rows than a record may hold: what
/// such a document means is not known, so it is not read as if a part of
/// it were not there.
fn decode(text: &str) -> Result<StoredDocument, String> {
    let read = serde_json::from_str::<serde_json::Value>(text).map_err(|e| e.to_string())?;
    let format = read.get("format").and_then(serde_json::Value::as_u64);
    if format != Some(u64::from(DOCUMENT_FORMAT)) {
        return Err(format!(
            "the stored record has format {format:?}; this release reads format {DOCUMENT_FORMAT}"
        ));
    }
    let stored = serde_json::from_str::<StoredDocument>(text).map_err(|e| e.to_string())?;
    let written = serde_json::to_value(&stored).map_err(|e| e.to_string())?;
    if let Some(held) = not_written(&read, &written, "") {
        return Err(format!("the stored record holds {held}"));
    }
    if stored.grants.len() > MAX_DECLARED_GRANTS
        || stored.successions.len() > MAX_RECORDED_SUCCESSIONS
    {
        return Err("the stored record holds more rows than a record may hold".to_string());
    }
    Ok(stored)
}

/// Whether `name` can be an operator's name for a grant: not empty, within
/// [`MAX_GRANT_NAME_BYTES`], no control character, no surrounding white
/// space, and no `@`, which sets the generation apart in the reference.
/// The reference's own format takes a longer name and one with an `@`; the
/// door admits neither.
fn is_a_grant_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_GRANT_NAME_BYTES
        && name.trim() == name
        && !name.chars().any(|c| c.is_control() || c == '@')
}

/// The owner key of the member `member` of `mob`.
fn member_key(mob: &MobId, member: &str) -> Result<WorkOwnerKey, String> {
    meerkat_mob::lower_agent_identity_owner_key(mob, &AgentIdentity::from(member))
        .map_err(|e| e.to_string())
}

/// The scope of `topics`.
fn scope_of(topics: &[String]) -> Result<WorkDecisionScope, String> {
    let topics = topics
        .iter()
        .map(|topic| WorkDecisionTopic::new(topic.clone()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    WorkDecisionScope::new(topics).map_err(|e| e.to_string())
}

impl StoredGrant {
    /// This row as the declared rows machine takes it. An error says what
    /// no longer builds.
    fn row(&self) -> Result<WorkDeclaredRow, String> {
        if !is_a_grant_name(&self.name) {
            return Err(format!("`{}` is no grant name", self.name));
        }
        let mob = MobId::from(self.mob.as_str());
        let name = WorkGrantRef::new(self.name.clone()).map_err(|e| e.to_string())?;
        let work = WorkItemId::new(self.work.clone()).map_err(|e| e.to_string())?;
        let scope = scope_of(&self.topics)?;
        let key = member_key(&mob, &self.member)?;
        let holder =
            WorkOrderParty::mob_member(key, self.seat.seat()).map_err(|e| e.to_string())?;
        let grant = WorkDeclaredGrant::new(name, holder, work, scope).map_err(|e| e.to_string())?;
        let grant = match self.terms.as_deref() {
            Some(terms) => grant.with_terms(terms.clone()).map_err(|e| e.to_string())?,
            None => grant,
        };
        Ok(WorkDeclaredRow::new(
            WorkDeclaredContent::Grant(grant),
            self.generation,
        ))
    }

    /// The reference the mob answers this grant under.
    pub(crate) fn reference(&self) -> String {
        format!("{}@{}", self.name, self.generation)
    }
}

impl StoredSuccession {
    /// This row as the declared rows machine takes it. An error says what
    /// no longer builds.
    fn row(&self) -> Result<WorkDeclaredRow, String> {
        let mob = MobId::from(self.mob.as_str());
        let work = WorkItemId::new(self.work.clone()).map_err(|e| e.to_string())?;
        let earlier = self.earlier.party()?;
        let later_key = member_key(&mob, &self.later_member)?;
        let later = WorkOrderParty::mob_member(later_key, self.later_seat.seat())
            .map_err(|e| e.to_string())?;
        let succession = WorkDeclaredSuccession::new(work, earlier, later, self.basis.basis())
            .map_err(|e| e.to_string())?;
        let content = WorkDeclaredContent::Succession(succession);
        Ok(if self.used {
            WorkDeclaredRow::new_used(content, self.generation)
        } else {
            WorkDeclaredRow::new(content, self.generation)
        })
    }

    /// The earlier party in the party's own wire form, `None` where the
    /// row's parts no longer build one.
    pub(crate) fn earlier_party(&self) -> Option<WorkOrderParty> {
        self.earlier.party().ok()
    }
}

/// One row as the record holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StoredRow {
    Grant(StoredGrant),
    Succession(StoredSuccession),
}

/// A stored row of one read of the record, beside the typed row the
/// machine was handed for it.
type ReadRow = (StoredRow, WorkDeclaredRow);

/// The stored rows of one read of the record.
type ReadRows = Vec<ReadRow>;

/// Why a request on the host's door changed nothing, or what is not known
/// of what it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeclarationRefusal {
    /// A value of the request is not one a row can hold.
    Invalid(String),
    /// The launch is a candidate: the mob answered that the launch does
    /// not speak for its composition. It changes no row.
    CandidateLaunch,
    /// Whether the launch speaks for its composition could not be read at
    /// this request. Nothing was changed; the request can be made again.
    LaunchNotRead,
    /// The host's records keep no realm document, so a declaration could
    /// not outlive the request.
    RecordsKeepNothing,
    /// The stored record cannot be read by this release. Nothing is
    /// written over it.
    RecordUnreadable(String),
    /// A write of the record did not answer that it was made. `state`
    /// says what stands in the mobs' loads.
    RecordOutcomeNotKnown {
        /// What the store answered.
        detail: String,
        /// What stands.
        state: &'static str,
    },
    /// The mob seats no such member now.
    MemberNotSeated {
        /// The member.
        member: String,
    },
    /// A grant of that name stands for another authority in a seat that is
    /// not known to have ended. It is withdrawn before the name is declared
    /// again.
    NameInUse {
        /// The name.
        name: String,
    },
    /// That succession stands on record with another basis.
    AlreadyRecorded,
    /// The record holds as many rows of that kind as it may.
    TooManyRows {
        /// The limit.
        limit: usize,
    },
    /// The mob's own record does not say that the earlier seat has ended.
    EarlierSeatNotEnded,
    /// The mob's roster was being changed; the request can be made again.
    RosterChanging,
    /// This host's record does not write the mob's table of declared rows:
    /// the handle the host holds for the mob is not on the host's lane, or
    /// the writer of this load of the mob is held elsewhere.
    NotTheHost,
    /// A fault of this module or of the declared rows machine's shell: no
    /// answer of the door's own.
    Fault(String),
}

impl DeclarationRefusal {
    /// The word a client reads in `data.kind`. A fault has none on the
    /// wire: the door answers it as an internal error.
    pub(crate) const fn kind(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "invalid",
            Self::CandidateLaunch => "candidate_launch",
            Self::LaunchNotRead => "launch_not_read",
            Self::RecordsKeepNothing => "records_keep_nothing",
            Self::RecordUnreadable(_) => "record_unreadable",
            Self::RecordOutcomeNotKnown { .. } => "record_outcome_not_known",
            Self::MemberNotSeated { .. } => "member_not_seated",
            Self::NameInUse { .. } => "name_in_use",
            Self::AlreadyRecorded => "already_recorded",
            Self::TooManyRows { .. } => "too_many_rows",
            Self::EarlierSeatNotEnded => "earlier_seat_not_ended",
            Self::RosterChanging => "roster_changing",
            Self::NotTheHost => "not_the_host",
            Self::Fault(_) => "fault",
        }
    }
}

impl std::fmt::Display for DeclarationRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(detail) | Self::Fault(detail) => write!(f, "{detail}"),
            Self::CandidateLaunch => f.write_str(
                "this launch is a candidate: it declares no host fact of the register and \
                 writes none",
            ),
            Self::LaunchNotRead => f.write_str(
                "whether this launch speaks for its composition could not be read now; \
                 nothing was changed; make the request again",
            ),
            Self::RecordsKeepNothing => f.write_str(
                "the host's records keep no realm document, so a host fact of the register \
                 cannot be recorded",
            ),
            Self::RecordUnreadable(detail) => write!(
                f,
                "the stored record of the register's host facts cannot be read ({detail}); \
                 nothing is written over it"
            ),
            Self::RecordOutcomeNotKnown { detail, state } => write!(
                f,
                "a write of the record did not answer that it was made ({detail}); {state}"
            ),
            Self::MemberNotSeated { member } => {
                write!(f, "the mob seats no member `{member}` now")
            }
            Self::NameInUse { name } => write!(
                f,
                "a grant named `{name}` stands for another authority whose seat is not known \
                 to have ended; withdraw it before the name is declared again"
            ),
            Self::AlreadyRecorded => f.write_str(
                "that succession stands on record with another basis; withdraw it before it \
                 is recorded again",
            ),
            Self::TooManyRows { limit } => {
                write!(
                    f,
                    "the record holds {limit} rows of that kind, the most it may"
                )
            }
            Self::EarlierSeatNotEnded => {
                f.write_str("the mob does not know that the earlier party's seat has ended")
            }
            Self::RosterChanging => {
                f.write_str("the mob's roster is being changed; make the request again")
            }
            Self::NotTheHost => f.write_str(
                "this host's record does not write the mob's table of declared rows: the \
                 handle the host holds for the mob is not on the host's lane, or the writer \
                 of this load is held elsewhere",
            ),
        }
    }
}

/// What an operator declares: a member of the request's mob decides about
/// `topics` for `work`, under `name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GrantRequest {
    pub(crate) name: String,
    pub(crate) member: String,
    pub(crate) work: String,
    pub(crate) topics: Vec<String>,
    pub(crate) terms: Option<WorkDecisionTerms>,
}

impl GrantRequest {
    /// Read the original topic list or a restricted grant. Check the
    /// entire object because serde can ignore fields on unit variants
    /// such as a delegation end attached to an agent convention.
    pub(crate) fn parse_scope(
        scope: &serde_json::Value,
    ) -> Result<(Vec<String>, Option<WorkDecisionTerms>), String> {
        #[derive(Deserialize, Serialize)]
        #[serde(deny_unknown_fields)]
        struct RestrictedScope {
            topics: Vec<String>,
            terms: WorkDecisionTerms,
        }

        if scope.is_array() {
            let topics = serde_json::from_value::<Vec<String>>(scope.clone())
                .map_err(|_| "scope holds a topic that is no string".to_string())?;
            return Ok((topics, None));
        }
        let restricted = serde_json::from_value::<RestrictedScope>(scope.clone())
            .map_err(|error| format!("invalid grant scope ({error})"))?;
        let written = serde_json::to_value(&restricted).map_err(|error| error.to_string())?;
        if let Some(extra) = not_written(scope, &written, "scope") {
            return Err(extra);
        }
        Ok((restricted.topics, Some(restricted.terms)))
    }
}

/// What an operator records: the member `later_member` of the request's
/// mob succeeds `earlier` on the responsibility for `work`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SuccessionRequest {
    pub(crate) work: String,
    pub(crate) earlier: WorkOrderParty,
    pub(crate) later_member: String,
    pub(crate) basis: StoredBasis,
}

/// Whether a request changed the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeclarationOutcome {
    /// The row was written and the mobs' loads were brought to it.
    Applied,
    /// The record held exactly this row for the seat the member holds now.
    Unchanged,
}

impl DeclarationOutcome {
    /// The wire word.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Unchanged => "unchanged",
        }
    }
}

/// How a row stands in this load of its mob: the mob's own one reading of
/// it (`MobWorkRegisterHostFacts::declared_row_standing`), in the door's
/// words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Standing {
    /// The row gives what it declares.
    InForce,
    /// The row gives nothing now; the word says why.
    NotInForce(&'static str),
    /// What the answer stands on could not be read; the word says which
    /// reading. Not a negative: the row may be in force.
    NotKnown(&'static str),
}

/// What the record holds for one mob, with how each row stands in this
/// load of it.
#[derive(Debug, Clone)]
pub(crate) struct DeclaredView {
    /// The document's revision, `None` where it could not be read.
    pub(crate) revision: Option<u64>,
    /// How long the host's records keep the document; `None`: not at all.
    pub(crate) retention: Option<RecordRetention>,
    /// Whether this launch declares and writes: `Some(false)` on a
    /// candidate launch, and `None` where it could not be read at this
    /// request whether the launch speaks.
    pub(crate) declares: Option<bool>,
    /// Why the stored record could not be read, where it could not.
    pub(crate) unreadable: Option<String>,
    /// The mob's grant rows.
    pub(crate) grants: Vec<(StoredGrant, Standing)>,
    /// The mob's succession rows.
    pub(crate) successions: Vec<(StoredSuccession, Standing)>,
}

/// What a release of an ended mob's rows did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReleasedRows {
    /// This many rows left the record.
    TakenOut(usize),
    /// No row leaves: the record holds none of the ended incarnation, the
    /// rows' own incarnation stands, the launch is a candidate, or the
    /// host's records keep no document.
    Kept,
    /// It could not be read whether a mob stands under the id. The rows
    /// stay on record, in no load's image, in force for nobody and counted
    /// against the limit; the release is asked again at the next call that
    /// reads what stands, and at the gateway's next start.
    Owed,
}

/// What stands under a mob's id, read from the host's own records without
/// loading a mob: the fact a release with a mob rests on.
#[async_trait::async_trait]
pub(crate) trait HostedMobStandings: Send + Sync {
    /// No mob, a mob in a stated incarnation, or not known.
    async fn standing_of(&self, mob_id: &str) -> WorkDeclaredMobStanding;
}

/// The time of a write, as a row keeps it.
fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Where the record is kept.
#[async_trait::async_trait]
pub(crate) trait DeclaredRecord: Send + Sync {
    /// How long it is kept. `None`: it is not kept.
    fn retention(&self) -> Option<RecordRetention>;
    /// The stored document, `None` where none was written.
    async fn read(&self) -> Result<Option<String>, String>;
    /// Replace the stored document, before this answers. An error is what
    /// the store answered: the record may or may not hold `document`.
    async fn write(&self, document: &str) -> Result<(), String>;
}

/// The record as one realm document of the host's records: the host's own,
/// under no mob's id, so the release of a mob's records leaves it.
struct RealmRecord(Arc<dyn PersistentMetadataStore>);

#[async_trait::async_trait]
impl DeclaredRecord for RealmRecord {
    fn retention(&self) -> Option<RecordRetention> {
        self.0.realm_document_retention()
    }

    async fn read(&self) -> Result<Option<String>, String> {
        self.0
            .realm_document(DECLARED_DOCUMENT)
            .await
            .map_err(|error| error.to_string())
    }

    async fn write(&self, document: &str) -> Result<(), String> {
        self.0
            .set_realm_document(DECLARED_DOCUMENT, Some(document))
            .await
            .map_err(|error| error.to_string())
    }
}

/// What one read of the stored record gave.
struct ReadRecord {
    /// What the machine is handed.
    read: WorkDeclaredRecordRead,
    /// Why the record could not be read, where it could not.
    unreadable: Option<String>,
    /// The stored rows, each beside its typed row; empty where not read.
    rows: ReadRows,
    /// The document's revision; `None` where it could not be read.
    revision: Option<u64>,
}

impl ReadRecord {
    /// The record holds no document.
    fn none() -> Self {
        Self {
            read: WorkDeclaredRecordRead::NoDocument,
            unreadable: None,
            rows: Vec::new(),
            revision: Some(0),
        }
    }

    /// The record could not be read, or holds a document this release does
    /// not read.
    fn unreadable(detail: String) -> Self {
        Self {
            read: WorkDeclaredRecordRead::NotReadable,
            unreadable: Some(detail),
            rows: Vec::new(),
            revision: None,
        }
    }
}

/// Read the stored record. Records that keep no document hold none.
async fn read_record(record: &dyn DeclaredRecord) -> ReadRecord {
    if record.retention().is_none() {
        return ReadRecord::none();
    }
    let text = match record.read().await {
        Ok(Some(text)) => text,
        Ok(None) => return ReadRecord::none(),
        Err(detail) => return ReadRecord::unreadable(detail),
    };
    let document = match decode(&text) {
        Ok(document) => document,
        Err(detail) => return ReadRecord::unreadable(detail),
    };
    let mut rows = Vec::with_capacity(document.grants.len() + document.successions.len());
    for grant in &document.grants {
        match grant.row() {
            Ok(row) => rows.push((StoredRow::Grant(grant.clone()), row)),
            Err(detail) => {
                return ReadRecord::unreadable(format!(
                    "the stored record holds a grant that builds no declared row ({}): {detail}",
                    grant.reference()
                ));
            }
        }
    }
    for succession in &document.successions {
        match succession.row() {
            Ok(row) => rows.push((StoredRow::Succession(succession.clone()), row)),
            Err(detail) => {
                return ReadRecord::unreadable(format!(
                    "the stored record holds a succession that builds no declared row (work \
                     {}, later member {}): {detail}",
                    succession.work, succession.later_member
                ));
            }
        }
    }
    ReadRecord {
        read: WorkDeclaredRecordRead::Document(WorkDeclaredRecord::new(
            document.revision,
            rows.iter().map(|(_, row)| row.clone()).collect(),
        )),
        unreadable: None,
        rows,
        revision: Some(document.revision),
    }
}

/// What a reading of whether the launch speaks hands the declared rows
/// machine. A reading that answered says what it answered. A reading that
/// was not made, the mob's refusal of it to the handle included, is "not
/// read": a host that could not read the fact is not known not to speak.
fn speaking_of(reading: Result<CompositionAuthority, MobError>) -> WorkDeclaredSpeaking {
    match reading {
        Ok(authority) if authority.speaks_for_composition() => WorkDeclaredSpeaking::Speaks,
        Ok(_) => WorkDeclaredSpeaking::DoesNotSpeak,
        Err(error) => {
            tracing::warn!(
                %error,
                "whether the launch speaks for its composition could not be read through the \
                 launch mob's handle; the host's record of the register's host facts changes \
                 nothing and states no image for this call"
            );
            WorkDeclaredSpeaking::NotRead
        }
    }
}

/// The document to store for `record`: each row of it as the stored row it
/// was read from, and the row the write makes as `made`. A used row is
/// stored as used.
fn stored_document(
    write: &WorkDeclaredWrite,
    read: &[ReadRow],
    made: Option<&StoredRow>,
) -> Result<StoredDocument, String> {
    let mut document = StoredDocument {
        format: DOCUMENT_FORMAT,
        revision: write.record.revision,
        grants: Vec::new(),
        successions: Vec::new(),
    };
    for row in &write.record.rows {
        let stored = read
            .iter()
            .find(|(_, typed)| typed.content == row.content && typed.generation == row.generation)
            .map(|(stored, _)| stored)
            .or_else(|| made.filter(|_| write.made.as_ref() == Some(row)));
        match stored {
            Some(StoredRow::Grant(grant)) => document.grants.push(grant.clone()),
            Some(StoredRow::Succession(succession)) => {
                let mut succession = succession.clone();
                succession.used = row.used;
                document.successions.push(succession);
            }
            None => {
                return Err(
                    "the declared rows machine asked for a write of a row this host has no \
                     stored form of"
                        .to_string(),
                );
            }
        }
    }
    Ok(document)
}

/// A fault of the declared rows machine's shell, as the door's own.
fn fault(error: WorkDeclaredRowsFault) -> DeclarationRefusal {
    DeclarationRefusal::Fault(format!(
        "the declared rows machine of the host's record: {error}"
    ))
}

/// An answer of the machine's shell this release does not read.
fn unread_answer(input: &str) -> DeclarationRefusal {
    DeclarationRefusal::Fault(format!(
        "the declared rows machine answered {input} with an answer this release does not read"
    ))
}

/// How a write of the record ended.
struct WriteEnd {
    outcome: WorkDeclaredWriteOutcome,
    /// What the store answered, where it did not answer that it wrote.
    detail: String,
}

/// One load of a mob, by the mob's id and the incarnation the load is of:
/// what a call names where it names a mob. It holds no handle of the mob.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Load {
    mob_id: String,
    incarnation: MobIncarnationId,
}

impl Load {
    /// The load `mob` is a handle of.
    fn of(mob: &MobHandle) -> Self {
        Self {
            mob_id: mob.mob_id().as_str().to_string(),
            incarnation: mob.work_register_host_facts().incarnation(),
        }
    }
}

/// A load this record writes: the one writer the load gave, the door the
/// load was given for the uses of its successions, and the incarnation of
/// the mob the load is of.
struct HeldLoad {
    /// The writer of the load's table: one for the load, kept for as long
    /// as this record writes the load. A load whose writer is dropped is
    /// left with no image and answers "not known" from then on.
    writer: MobWorkDeclaredRowsWriter,
    /// The load's door, held here for as long as the writer is. The load
    /// keeps the door weakly, so this reference is what keeps it alive: a
    /// load whose entry this record let go of has no door to ask, and its
    /// uses are not known. The door holds this record weakly in its turn,
    /// so holding it here closes no ring.
    _door: Arc<dyn MobWorkSuccessionUses>,
    /// The incarnation of the mob at the take.
    incarnation: MobIncarnationId,
}

/// The door a load is given for the uses of its successions
/// ([`MobWorkSuccessionUses`]). The host keeps it beside the load's writer
/// for as long as it writes the load. The door owns nothing of the load
/// and nothing of this record: it reaches the record by a weak reference
/// and names its load by the mob's id and incarnation. It holds no writer
/// and no handle.
struct Uses {
    shell: Weak<Inner>,
    load: Load,
}

#[async_trait::async_trait]
impl MobWorkSuccessionUses for Uses {
    async fn use_succession(
        &self,
        slot: &WorkDeclaredSlot,
        generation: u64,
    ) -> WorkSuccessionUseAnswer {
        // The host's record is gone (the host is shutting down): nothing
        // was read, so nothing is said of the row.
        let Some(inner) = self.shell.upgrade() else {
            return WorkSuccessionUseAnswer::NotKnown;
        };
        let load = self.load.clone();
        let slot = slot.clone();
        // The one who awaits a use is the mob, inside its own step of a
        // take-over: a section that ends without an answer, by a panic as
        // by a cancellation, is answered here and unwinds nothing there.
        match tokio::spawn(async move { inner.use_succession(&load, &slot, generation).await })
            .await
        {
            Ok(answer) => answer,
            Err(ended) => {
                tracing::error!(
                    mob_id = %self.load.mob_id,
                    panicked = ended.is_panic(),
                    "the use of a succession was not carried to its end on the host's record \
                     of the register's host facts; it is answered as not known"
                );
                WorkSuccessionUseAnswer::NotKnown
            }
        }
    }
}

/// What one launch's record holds between two calls: the declared rows
/// machine of the realm, the writers of the loads the host brought an
/// image to, and whether the first read of the run asked its releases.
struct Run {
    /// Where the record is kept.
    record: Box<dyn DeclaredRecord>,
    /// The handle of the launch's own mob: whether the launch speaks is
    /// read through it, once in every call.
    launch_mob: MobHandle,
    /// What stands under a mob's id, from the host's own records.
    standings: Weak<dyn HostedMobStandings>,
    /// The value that holds this run, for the doors the loads are given.
    /// Weak: a door must not keep the record, and with it the load's own
    /// writer, alive.
    shell: Weak<Inner>,
    /// The declared rows machine: one for the launch.
    rows: WorkDeclaredRows,
    /// Whether the machine's run opened; its fault's words where not.
    opened: Result<(), String>,
    /// Each load the host writes, by mob id. A load gives one writer, so a
    /// mob loaded again replaces its entry; an entry goes otherwise only
    /// where a release read that no mob stands under the id.
    loads: BTreeMap<String, HeldLoad>,
    /// Whether the first read of this run that ended as a record asked a
    /// release for every mob and incarnation its rows name.
    swept: bool,
}

impl Run {
    fn new(
        record: Box<dyn DeclaredRecord>,
        launch_mob: MobHandle,
        standings: Weak<dyn HostedMobStandings>,
        shell: Weak<Inner>,
    ) -> Self {
        let mut rows = WorkDeclaredRows::new();
        let opened = rows
            .open(
                record.retention().is_some(),
                u64::try_from(MAX_DECLARED_GRANTS).unwrap_or(u64::MAX),
            )
            .map_err(|error| {
                format!("the declared rows machine of the host's record did not open: {error}")
            });
        Self {
            record,
            launch_mob,
            standings,
            shell,
            rows,
            opened,
            loads: BTreeMap::new(),
            swept: false,
        }
    }

    /// What stands under `mob_id` now, from the host's own records.
    async fn standing_of(&self, mob_id: &str) -> WorkDeclaredMobStanding {
        match self.standings.upgrade() {
            Some(standings) => standings.standing_of(mob_id).await,
            None => WorkDeclaredMobStanding::NotKnown,
        }
    }

    /// Whether this record writes the load `load`: it holds a writer for
    /// the mob's id that a load of that incarnation gave.
    fn writes(&self, load: &Load) -> bool {
        self.loads
            .get(&load.mob_id)
            .is_some_and(|held| held.incarnation == load.incarnation)
    }

    /// Hold the writer of the load of `mob`. Taking it answers which load
    /// this is: a writer that is given is a new load's, and one that was
    /// taken before is a load this record already writes where the writer
    /// it holds under the mob's id is of the same incarnation. A new load
    /// is given the door for the uses of its successions in the same step,
    /// before any image is brought to it.
    ///
    /// A writer that is given takes the place of the one this record holds
    /// under the id, whatever incarnation that one is of, and the earlier
    /// writer is dropped, which leaves its load with no image. That is
    /// right for every load the host makes, since the host takes each
    /// load's writer where the load is made: an earlier load of the same
    /// incarnation is over (a mob has one load at a time, and the mob set
    /// makes the next one only once the actor of the one before has
    /// ended), and a held writer of another incarnation is of a mob that
    /// was destroyed before the one that gives its writer now was created,
    /// whose release is still to be made and is asked in the same call.
    ///
    /// ONE path is not guarded here: a handle of an ended incarnation
    /// whose load never gave its writer, used after a mob was created
    /// under the id, would take the place of the standing load. No load of
    /// this host is left with its writer untaken. Not read: whether the mob
    /// set lets a mob be created under an id while a handle of the
    /// destroyed mob is still held; if it does not, that path cannot exist
    /// on one host.
    fn hold_writer(&mut self, mob: &MobHandle) -> Result<(), DeclarationRefusal> {
        let load = Load::of(mob);
        let refused = match mob.work_declared_rows_writer() {
            Ok(writer) => {
                let door: Arc<dyn MobWorkSuccessionUses> = Arc::new(Uses {
                    shell: self.shell.clone(),
                    load: load.clone(),
                });
                writer.serve_uses(&door);
                self.loads.insert(
                    load.mob_id,
                    HeldLoad {
                        writer,
                        _door: door,
                        incarnation: load.incarnation,
                    },
                );
                return Ok(());
            }
            Err(MobWorkRegisterHostError::WriterTaken) if self.writes(&load) => return Ok(()),
            Err(error) => error,
        };
        tracing::error!(
            mob_id = %load.mob_id,
            error = %refused,
            "the host's record of the register's host facts does not hold the writer of this \
             load of the mob; the load is brought to no image by it"
        );
        Err(DeclarationRefusal::NotTheHost)
    }

    /// Bring every load this record writes to `image`. The one thing a
    /// load refuses is an image older than the one it holds, which changes
    /// nothing there; the calls of this record are in one order, so a
    /// refusal is said in the host's log and changes no answer of the door.
    fn bring(&self, image: &WorkDeclaredImage) {
        for (mob_id, held) in &self.loads {
            if let Err(error) = held.writer.bring_to(image) {
                tracing::warn!(
                    mob_id,
                    %error,
                    "a load of a mob was not brought to an image of the declared rows"
                );
            }
        }
    }

    /// Write the record the machine asked for and report the write's end:
    /// the loads are brought to the image while the write is under way and
    /// to the image its end leaves.
    ///
    /// Where the write's end is not known, the record itself says what the
    /// write did: it is read once more here, in the same section, and the
    /// loads are brought to the image that read leaves. Where that read is
    /// taken as the record, a load's next question is answered by the
    /// record; where it states no image, every row is not known until the
    /// next read. The call's own answer stays what the unknown end gave:
    /// this read does not change how the write ended.
    async fn write(
        &mut self,
        write: &WorkDeclaredWrite,
        read: &[ReadRow],
        made: Option<&StoredRow>,
    ) -> Result<WriteEnd, DeclarationRefusal> {
        self.bring(&write.image);
        let (outcome, detail) = match stored_document(write, read, made).and_then(|d| encode(&d)) {
            Err(detail) => (WorkDeclaredWriteOutcome::NotWritten, detail),
            Ok(text) => match self.record.write(&text).await {
                Ok(()) => (WorkDeclaredWriteOutcome::Written, String::new()),
                Err(detail) => (WorkDeclaredWriteOutcome::OutcomeNotKnown, detail),
            },
        };
        let ended = self.rows.write_ended(outcome).map_err(fault)?;
        self.bring(ended.image());
        if matches!(outcome, WorkDeclaredWriteOutcome::OutcomeNotKnown) {
            self.read_after_an_unknown_end().await;
        }
        Ok(WriteEnd { outcome, detail })
    }

    /// Read the record once after a write of it ended with no known
    /// outcome, hand the read to the machine and bring the loads to the
    /// image it leaves. Where the record cannot be read now either, nothing
    /// is handed in: the rows the write was for stay out of every load's
    /// image until the record is next read, by a request of the host's door
    /// or a load of a mob.
    async fn read_after_an_unknown_end(&mut self) {
        let read = read_record(self.record.as_ref()).await;
        if let Some(detail) = &read.unreadable {
            tracing::warn!(
                detail,
                "after a write of the record of the register's host facts with no known \
                 outcome the record could not be read either; the rows the write was for stay \
                 out of every load's image until the record is next read"
            );
            return;
        }
        let speaking = speaking_of(
            crate::mob_handle_runtime::composition_authority_read_through(&self.launch_mob),
        );
        match self.rows.adopt_record(&read.read, speaking) {
            Ok(adopted) => self.bring(adopted.image()),
            Err(error) => tracing::error!(
                detail = %fault(error),
                "the read of the record after a write with no known outcome was not taken by \
                 the declared rows machine"
            ),
        }
    }
}

/// What a call knows once it has entered: what was read of the launch and
/// of the record at this call.
struct Entered {
    /// Whether the launch speaks, as read at this call.
    speaking: WorkDeclaredSpeaking,
    /// Why the stored record could not be read, where it could not.
    unreadable: Option<String>,
    /// The stored rows, each beside its typed row.
    rows: ReadRows,
    /// The document's revision; `None` where it could not be read.
    revision: Option<u64>,
}

impl Entered {
    /// What a call that has no input for the machine answers: the same
    /// refusals the machine gives a change, in the same order.
    fn refusal_of_a_change(&self) -> Result<(), DeclarationRefusal> {
        match self.speaking {
            WorkDeclaredSpeaking::Speaks => {}
            WorkDeclaredSpeaking::DoesNotSpeak => return Err(DeclarationRefusal::CandidateLaunch),
            _ => return Err(DeclarationRefusal::LaunchNotRead),
        }
        match &self.unreadable {
            Some(detail) => Err(DeclarationRefusal::RecordUnreadable(detail.clone())),
            None => Ok(()),
        }
    }

    /// A refusal of the machine, in the door's words. `in_use` is what the
    /// door answers where another authority stands in the slot.
    fn refused(
        &self,
        refusal: WorkDeclaredRowsRefusal,
        member: &str,
        in_use: DeclarationRefusal,
    ) -> DeclarationRefusal {
        match refusal {
            WorkDeclaredRowsRefusal::CandidateLaunch => DeclarationRefusal::CandidateLaunch,
            WorkDeclaredRowsRefusal::SpeakingNotRead => DeclarationRefusal::LaunchNotRead,
            WorkDeclaredRowsRefusal::RecordsKeepNothing => DeclarationRefusal::RecordsKeepNothing,
            WorkDeclaredRowsRefusal::RecordNotReadable => {
                DeclarationRefusal::RecordUnreadable(self.unreadable.clone().unwrap_or_default())
            }
            WorkDeclaredRowsRefusal::MemberNotSeated => DeclarationRefusal::MemberNotSeated {
                member: member.to_string(),
            },
            // The one seat fact this door hands in that can be "not known"
            // is the earlier seat's, while the mob's roster is being
            // changed: the member's own seat is read from a state that is
            // always there.
            WorkDeclaredRowsRefusal::SeatNotKnown => DeclarationRefusal::RosterChanging,
            WorkDeclaredRowsRefusal::EarlierSeatNotEnded => DeclarationRefusal::EarlierSeatNotEnded,
            WorkDeclaredRowsRefusal::NameInUse => in_use,
            WorkDeclaredRowsRefusal::TooManyRows => DeclarationRefusal::TooManyRows {
                limit: MAX_DECLARED_GRANTS,
            },
            // A use of a succession is no request of this door, and this
            // door settles the owed releases of the mob it names before
            // its input: a refusal of a use, or of an owed row, here is a
            // fault.
            other => DeclarationRefusal::Fault(format!(
                "the declared rows machine refused a request of the host's door as {other:?}"
            )),
        }
    }
}

/// What stands in the mobs' loads after a write of no known outcome, by
/// the change the write was for. The record is read again in the same
/// request ([`Run::read_after_an_unknown_end`]); these sentences say both
/// what that read gives where it was taken as the record, and what stands
/// where it was not: the read failed, or it was made and stated no image
/// (the launch could not be read at that moment, or the machine holds the
/// read as not readable), and then every row is not known until the next
/// read.
const GRANT_WRITE_NOT_KNOWN: &str = "the record may hold the grant; it was read again in this \
                                     request: where that read was taken as the record, every \
                                     load answers by what the record holds, and where it was \
                                     not, the grant is not known in any load until the record \
                                     is next read";
const GRANT_WITHDRAWAL_NOT_KNOWN: &str = "the record may still hold the grant; it was read \
                                          again in this request: where that read was taken as \
                                          the record, every load answers by what the record \
                                          holds, and where it was not, the grant is not known \
                                          in any load until the record is next read";
const SUCCESSION_WRITE_NOT_KNOWN: &str = "the record may hold the succession; it was read \
                                          again in this request: where that read was taken as \
                                          the record, every load answers by what the record \
                                          holds, and where it was not, the succession is not \
                                          known in any load until the record is next read";
const SUCCESSION_WITHDRAWAL_NOT_KNOWN: &str = "the record may still hold the succession; it \
                                               was read again in this request: where that \
                                               read was taken as the record, every load \
                                               answers by what the record holds, and where it \
                                               was not, the succession is not known in any \
                                               load until the record is next read";
const RELEASE_WRITE_NOT_KNOWN: &str = "the record may still hold the rows of the ended mob; it \
                                       was read again in this request: where that read was \
                                       taken as the record, every load answers by what the \
                                       record holds, and where it was not, those rows are not \
                                       known in any load until the record is next read";
/// The same for a release a request asked before its own input. The
/// request may be a read, and the release may be of an ended incarnation
/// under an id another incarnation stands under: the sentence fits both.
const OWED_RELEASE_WRITE_NOT_KNOWN: &str = "the write was of a release this request asked \
                                            first, of rows an ended incarnation of a mob left \
                                            in the record; nothing else of the request was \
                                            begun; the record may still hold those rows; it \
                                            was read again in this request: where that read \
                                            was taken as the record, every load answers by \
                                            what the record holds, and where it was not, \
                                            those rows are not known in any load until the \
                                            record is next read";

/// Why a stored record is not readable where this module's reader found
/// nothing wrong with the document: the declared rows machine holds the
/// read as not readable. The door takes the machine's word and names what
/// the machine holds a read so for as alternatives, never one of them as
/// the fact: this module keeps no copy of the machine's checks.
const RECORD_HELD_NOT_READABLE: &str = "the declared rows machine holds this read of the stored \
                                        record as not readable: the record is behind what this \
                                        run of the host read or wrote of it (an earlier \
                                        revision, or no document where there was one), or a \
                                        row of it does not fit the document; nothing is \
                                        written over it";

/// The host's record of the register's host facts: the owner of the stored
/// document and the one holder of the writers of the mobs' tables.
///
/// One per host. Every call runs, on a task of its own, under one lock of
/// this value: it reads the stored document anew, hands it to the one
/// declared rows machine of the launch, and brings the loads to what the
/// machine states.
pub(crate) struct WorkRegisterDeclarations {
    inner: Arc<Inner>,
}

struct Inner {
    /// One call at a time, from its read of the record to after the store
    /// call of its last write.
    run: tokio::sync::Mutex<Run>,
}

impl std::fmt::Debug for WorkRegisterDeclarations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkRegisterDeclarations")
            .finish_non_exhaustive()
    }
}

/// Run `section` to its end on a task of its own and answer what it
/// answered. The task holds the record's lock from the section's read of
/// the record to the end of its last write's store call, so a caller that
/// is dropped while it waits here does not let another call read the
/// record before that store call is over.
async fn to_its_end<T, Section>(section: Section) -> Result<T, DeclarationRefusal>
where
    T: Send + 'static,
    Section: std::future::Future<Output = T> + Send + 'static,
{
    match tokio::spawn(section).await {
        Ok(answer) => Ok(answer),
        Err(ended) if ended.is_panic() => std::panic::resume_unwind(ended.into_panic()),
        Err(_ended) => Err(DeclarationRefusal::Fault(
            "the call on the host's record of the register's host facts was ended before it \
             answered: what it did is not known"
                .to_string(),
        )),
    }
}

impl WorkRegisterDeclarations {
    /// The record of a host whose records are `store`. `launch_mob` is the
    /// handle of the launch's own mob, through which each call reads
    /// whether the launch speaks. It must be the OBSERVER side of that
    /// handle, the one the launch's runtime holds once it has rebound
    /// itself to the observer: this record lives as long as the host, and a
    /// handle that owns the mob publicly would keep the mob open for it. A
    /// caller that hands an owning clone drops the record before it shuts
    /// the mob down. `standings` reads what stands under a mob's id from
    /// the host's own records.
    pub(crate) fn over(
        store: Arc<dyn PersistentMetadataStore>,
        launch_mob: MobHandle,
        standings: Weak<dyn HostedMobStandings>,
    ) -> Self {
        Self::over_record(Box::new(RealmRecord(store)), launch_mob, standings)
    }

    /// [`Self::over`], kept in `record`.
    pub(crate) fn over_record(
        record: Box<dyn DeclaredRecord>,
        launch_mob: MobHandle,
        standings: Weak<dyn HostedMobStandings>,
    ) -> Self {
        Self {
            inner: Arc::new_cyclic(|shell| Inner {
                run: tokio::sync::Mutex::new(Run::new(
                    record,
                    launch_mob,
                    standings,
                    Weak::clone(shell),
                )),
            }),
        }
    }

    /// Keep the record in `record` from the next call on: for rows of what
    /// a write the store did not answer leaves behind, on a host whose own
    /// record holds the writers of its mobs' loads.
    #[cfg(test)]
    pub(crate) async fn keep_record_in_for_test(&self, record: Box<dyn DeclaredRecord>) {
        self.inner.run.lock().await.record = record;
    }

    /// Read whether the launch speaks through `handle` from the next call
    /// on: for rows of a reading the mob refuses.
    #[cfg(test)]
    pub(crate) async fn read_the_launch_through_for_test(&self, handle: MobHandle) {
        self.inner.run.lock().await.launch_mob = handle;
    }

    /// Read what stands under a mob's id through `standings` from the next
    /// call on: for rows of a standing the host's records cannot give.
    #[cfg(test)]
    pub(crate) async fn read_standings_through_for_test(
        &self,
        standings: Weak<dyn HostedMobStandings>,
    ) {
        self.inner.run.lock().await.standings = standings;
    }

    /// This load of `mob` is brought to the image of the record: the host
    /// takes the writer of the load's table, reads its record and hands
    /// the load what the declared rows machine states. Called once per
    /// load, before the mob answers a request. Until it has run, and where
    /// the record could not be read or it could not be read whether the
    /// launch speaks, the load answers "not known".
    ///
    /// It writes nothing to the record but the releases that are owed: the
    /// rows of an incarnation of a mob that has ended leave it here, where
    /// it can now be read what stands under their mob's id.
    pub(crate) async fn bring_load(&self, mob: &MobHandle) {
        let inner = Arc::clone(&self.inner);
        let mob = mob.clone();
        let brought = to_its_end(async move { inner.bring_load(&mob).await }).await;
        if let Err(refusal) = brought {
            tracing::error!(
                detail = %refusal,
                "a load of a mob was not brought to the host's record of the register's host \
                 facts"
            );
        }
    }

    /// Take the rows of an ended mob out of the record: the rows of the
    /// mob `mob_id` in the incarnation `ended`, or every row under that id
    /// where the caller does not know which incarnation ended (`None`),
    /// except the rows of an incarnation that stands under the id now. The
    /// host calls it once its mob set destroyed the mob: no door reaches
    /// the rows of a mob the host serves no more, and they would count
    /// against the limits that hold for all the host's mobs together.
    ///
    /// What stands under the id is read here, inside the record's own
    /// serialization, from the host's records and without loading a mob.
    pub(crate) async fn release_rows_of_ended_mob(
        &self,
        mob_id: &str,
        ended: Option<MobIncarnationId>,
    ) -> Result<ReleasedRows, DeclarationRefusal> {
        let inner = Arc::clone(&self.inner);
        let mob_id = mob_id.to_string();
        to_its_end(async move { inner.release(&mob_id, ended).await }).await?
    }

    /// Declare a decision grant on `mob` and record it: the member holds
    /// it in the seat the mob gives it at this request.
    pub(crate) async fn declare_grant(
        &self,
        mob: &MobHandle,
        request: &GrantRequest,
    ) -> Result<(StoredGrant, DeclarationOutcome), DeclarationRefusal> {
        let inner = Arc::clone(&self.inner);
        let mob = mob.clone();
        let request = request.clone();
        to_its_end(async move { inner.declare_grant(&mob, &request).await }).await?
    }

    /// Withdraw the grant `name` of `mob`; whether the record held one.
    pub(crate) async fn withdraw_grant(
        &self,
        mob: &MobHandle,
        name: &str,
    ) -> Result<bool, DeclarationRefusal> {
        let inner = Arc::clone(&self.inner);
        let mob = mob.clone();
        let slot = WorkGrantRef::new(name.to_string())
            .ok()
            .map(|name| WorkDeclaredSlot::grant(mob.mob_id().as_str(), name));
        to_its_end(async move {
            inner
                .withdraw(&mob, slot.as_ref(), GRANT_WITHDRAWAL_NOT_KNOWN)
                .await
        })
        .await?
    }

    /// Record that a member of `mob` succeeds a party on the responsibility
    /// for one work item: the member in the seat the mob gives it at this
    /// request.
    pub(crate) async fn record_succession(
        &self,
        mob: &MobHandle,
        request: &SuccessionRequest,
    ) -> Result<(StoredSuccession, DeclarationOutcome), DeclarationRefusal> {
        let inner = Arc::clone(&self.inner);
        let mob = mob.clone();
        let request = request.clone();
        to_its_end(async move { inner.record_succession(&mob, &request).await }).await?
    }

    /// Withdraw the succession of `work` from `earlier` to the member
    /// `later_member` of `mob`; whether the record held one.
    pub(crate) async fn withdraw_succession(
        &self,
        mob: &MobHandle,
        work: &str,
        earlier: &WorkOrderParty,
        later_member: &str,
    ) -> Result<bool, DeclarationRefusal> {
        let inner = Arc::clone(&self.inner);
        let mob = mob.clone();
        let slot = match (
            WorkItemId::new(work.to_string()),
            member_key(mob.mob_id(), later_member),
            StoredParty::of(earlier),
        ) {
            (Ok(work), Ok(later), Some(_)) => Some(WorkDeclaredSlot::succession(
                mob.mob_id().as_str(),
                work,
                earlier.clone(),
                later,
            )),
            _ => None,
        };
        to_its_end(async move {
            inner
                .withdraw(&mob, slot.as_ref(), SUCCESSION_WITHDRAWAL_NOT_KNOWN)
                .await
        })
        .await?
    }

    /// What the record holds for `mob`, and how each row stands in this
    /// load of it, by the mob's own one reading of a row. It writes
    /// nothing but releases of ended incarnations' rows.
    ///
    /// A stored record that could not be read is an answer: the view says
    /// why and lists no row. A read whose entry fails for another cause (a
    /// release's write with no known outcome, a fault, a section that was
    /// ended) is refused as a change is for that cause.
    pub(crate) async fn read(&self, mob: &MobHandle) -> Result<DeclaredView, DeclarationRefusal> {
        let inner = Arc::clone(&self.inner);
        let handle = mob.clone();
        to_its_end(async move { inner.read(&handle).await }).await?
    }
}

impl Inner {
    /// THE one function every call enters, under the record's lock: read
    /// whether the launch speaks, read the stored record, hand both to the
    /// machine, ask the releases that are owed, and bring the loads to the
    /// image. `named` is the load of the mob the call names, where this
    /// record writes that load: the load proves that its incarnation
    /// stands under the mob's id.
    ///
    /// The releases asked first are, at the first read of the run that
    /// ends as a record, one for every mob and incarnation the record's
    /// rows name, and afterwards the releases the machine holds as owed;
    /// at every read, also one for every other incarnation the record's
    /// rows name under the id of the mob the call names, which is loaded.
    /// The entry's OWN bring, to the image of its read, comes after they
    /// are asked. That is all the order covers: the write of a release
    /// brings the loads while it is under way and at its end, and so does
    /// the read after an end that is not known, before the releases that
    /// remain are asked. Nothing is put in force by that: a row gives
    /// something only in the load whose member sits in the row's seat. A
    /// release that wrote makes the call read the record once more, so
    /// what the call's own input reads is the record as it stands.
    ///
    /// A read the machine holds as not readable is not readable for the
    /// door either, whatever this module's own reader found: a stored
    /// record that is behind what this run read or wrote of it is one.
    async fn enter(
        &self,
        run: &mut Run,
        named: Option<&Load>,
    ) -> Result<Entered, DeclarationRefusal> {
        if let Err(detail) = &run.opened {
            return Err(DeclarationRefusal::Fault(detail.clone()));
        }
        // A load this record does not write proves nothing here.
        let named = named
            .filter(|load| run.writes(load))
            .map(|load| (load.mob_id.clone(), load.incarnation));
        for _read in 0..ENTER_READS {
            let speaking = speaking_of(
                crate::mob_handle_runtime::composition_authority_read_through(&run.launch_mob),
            );
            let read = read_record(run.record.as_ref()).await;
            let adopted = run.rows.adopt_record(&read.read, speaking).map_err(fault)?;
            let held_not_readable =
                matches!(adopted, WorkDeclaredRecordAnswer::HeldNotReadable { .. });
            let mut image = adopted.image().clone();
            let mut wrote = false;
            if matches!(adopted, WorkDeclaredRecordAnswer::Adopted { .. })
                && speaking == WorkDeclaredSpeaking::Speaks
            {
                let sweep = !run.swept;
                let of_the_record = read.rows.iter().map(|(_, row)| {
                    (
                        row.content.mob().to_string(),
                        row.content.seat().mob_incarnation,
                    )
                });
                let mut asked: BTreeSet<(String, MobIncarnationId)> = if sweep {
                    of_the_record.clone().collect()
                } else {
                    run.rows
                        .owed_releases()
                        .into_iter()
                        .map(|owed| (owed.mob, owed.incarnation))
                        .collect()
                };
                if let Some((named, stands)) = &named {
                    // The mob this call names is loaded, so it is read
                    // here that every other incarnation under its id has
                    // ended: a release of theirs that was not made (its
                    // write did not land) is asked again.
                    asked.extend(
                        of_the_record.filter(|(mob_id, incarnation)| {
                            mob_id == named && incarnation != stands
                        }),
                    );
                }
                for (mob_id, incarnation) in asked {
                    let now = match &named {
                        Some((named, stands)) if *named == mob_id => {
                            WorkDeclaredMobStanding::Stands(*stands)
                        }
                        _ => run.standing_of(&mob_id).await,
                    };
                    if sweep && now == WorkDeclaredMobStanding::Stands(incarnation) {
                        // The rows' own incarnation stands: nothing leaves
                        // and nothing is owed.
                        continue;
                    }
                    if !sweep && now == WorkDeclaredMobStanding::NotKnown {
                        // Still owed: asked again at the next call.
                        continue;
                    }
                    match run
                        .rows
                        .release_with_mob(&mob_id, Some(incarnation), now)
                        .map_err(fault)?
                    {
                        Ok(WorkDeclaredReleaseAnswer::RowsKept { image: kept }) => image = kept,
                        Ok(WorkDeclaredReleaseAnswer::Owed { image: owed }) => image = owed,
                        Ok(WorkDeclaredReleaseAnswer::WriteRequested(write)) => {
                            let end = run.write(&write, &read.rows, None).await?;
                            match end.outcome {
                                WorkDeclaredWriteOutcome::Written => {
                                    if now == WorkDeclaredMobStanding::NoMob {
                                        run.loads.remove(&mob_id);
                                    }
                                    // The machine's record moved: the
                                    // call reads the stored record once
                                    // more after the releases of this
                                    // read are asked.
                                    wrote = true;
                                }
                                WorkDeclaredWriteOutcome::NotWritten => {
                                    return Err(DeclarationRefusal::Fault(end.detail));
                                }
                                _ => {
                                    return Err(DeclarationRefusal::RecordOutcomeNotKnown {
                                        detail: end.detail,
                                        state: OWED_RELEASE_WRITE_NOT_KNOWN,
                                    });
                                }
                            }
                        }
                        Ok(_) => return Err(unread_answer("a release")),
                        // The launch speaks and its record is read: the
                        // machine refuses a release here only where the
                        // host's records keep no document, and then the
                        // record holds no row.
                        Err(WorkDeclaredRowsRefusal::RecordsKeepNothing) => {}
                        Err(other) => {
                            return Err(DeclarationRefusal::Fault(format!(
                                "the declared rows machine refused a release of an ended \
                                 mob's rows as {other:?}"
                            )));
                        }
                    }
                }
                // Every release of this read was asked.
                run.swept = true;
            }
            if wrote {
                // What the call's own input reads is the record as it
                // stands after the releases.
                continue;
            }
            run.bring(&image);
            if held_not_readable && read.unreadable.is_none() {
                // This module's reader found a document, or none, and the
                // machine holds the read as not readable. The machine's
                // word stands, and no row of that read is shown.
                return Ok(Entered {
                    speaking,
                    unreadable: Some(RECORD_HELD_NOT_READABLE.to_string()),
                    rows: Vec::new(),
                    revision: None,
                });
            }
            return Ok(Entered {
                speaking,
                unreadable: read.unreadable,
                rows: read.rows,
                revision: read.revision,
            });
        }
        Err(DeclarationRefusal::Fault(
            "the host's record of the register's host facts was written by its own releases \
             at every read of one call"
                .to_string(),
        ))
    }

    async fn bring_load(&self, mob: &MobHandle) {
        let mut run = self.run.lock().await;
        if run.hold_writer(mob).is_err() {
            return;
        }
        match self.enter(&mut run, Some(&Load::of(mob))).await {
            Ok(entered) => {
                if let Some(detail) = entered.unreadable {
                    tracing::error!(
                        mob_id = %mob.mob_id(),
                        detail,
                        "the stored record of the register's host facts could not be read; \
                         this load of the mob answers \"not known\" for every grant and \
                         succession, and the record is left as it is"
                    );
                }
            }
            Err(refusal) => tracing::error!(
                mob_id = %mob.mob_id(),
                detail = %refusal,
                "this load of the mob was not brought to the host's record of the register's \
                 host facts"
            ),
        }
    }

    async fn release(
        &self,
        mob_id: &str,
        ended: Option<MobIncarnationId>,
    ) -> Result<ReleasedRows, DeclarationRefusal> {
        let mut run = self.run.lock().await;
        let entered = self.enter(&mut run, None).await?;
        let now = run.standing_of(mob_id).await;
        let answer = run
            .rows
            .release_with_mob(mob_id, ended, now)
            .map_err(fault)?;
        if now == WorkDeclaredMobStanding::NoMob {
            // No mob stands under the id: the load this record wrote is
            // gone, and a mob created under the id is another load.
            run.loads.remove(mob_id);
        }
        match answer {
            Ok(WorkDeclaredReleaseAnswer::RowsKept { image }) => {
                run.bring(&image);
                Ok(ReleasedRows::Kept)
            }
            Ok(WorkDeclaredReleaseAnswer::Owed { image }) => {
                run.bring(&image);
                Ok(ReleasedRows::Owed)
            }
            Ok(WorkDeclaredReleaseAnswer::WriteRequested(write)) => {
                let taken_out = write.taken_out.len();
                let end = run.write(&write, &entered.rows, None).await?;
                match end.outcome {
                    WorkDeclaredWriteOutcome::Written => Ok(ReleasedRows::TakenOut(taken_out)),
                    WorkDeclaredWriteOutcome::NotWritten => {
                        Err(DeclarationRefusal::Fault(end.detail))
                    }
                    _ => Err(DeclarationRefusal::RecordOutcomeNotKnown {
                        detail: end.detail,
                        state: RELEASE_WRITE_NOT_KNOWN,
                    }),
                }
            }
            Ok(_) => Err(unread_answer("a release")),
            // A candidate launch and a host whose records keep nothing
            // take no row out: that is an answer, not a failed release.
            Err(
                WorkDeclaredRowsRefusal::CandidateLaunch
                | WorkDeclaredRowsRefusal::RecordsKeepNothing,
            ) => Ok(ReleasedRows::Kept),
            Err(refusal) => Err(entered.refused(
                refusal,
                "",
                DeclarationRefusal::Fault(
                    "the declared rows machine refused a release as a name in use".to_string(),
                ),
            )),
        }
    }

    /// Whether the seat of the row that stands in the slot of
    /// `declaration` is KNOWN to have ended, by the mob's own one reading
    /// of that row. A seat that stands, one the mob cannot tell about and a
    /// member the mob merely does not seat at this moment are not.
    fn slot_seat_ended(
        run: &Run,
        facts: &MobWorkRegisterHostFacts,
        declaration: &WorkDeclaration,
    ) -> Result<bool, DeclarationRefusal> {
        Ok(run
            .rows
            .row_in(&declaration.slot())
            .map_err(fault)?
            .is_some_and(|row| seat_known_ended(facts.declared_row_standing(&row))))
    }

    async fn declare_grant(
        &self,
        mob: &MobHandle,
        request: &GrantRequest,
    ) -> Result<(StoredGrant, DeclarationOutcome), DeclarationRefusal> {
        // The request's values build before anything is read or written.
        if !is_a_grant_name(&request.name) {
            return Err(DeclarationRefusal::Invalid(format!(
                "`{}` is no grant name",
                request.name
            )));
        }
        let invalid = DeclarationRefusal::Invalid;
        let name = WorkGrantRef::new(request.name.clone()).map_err(|e| invalid(e.to_string()))?;
        let member = member_key(mob.mob_id(), &request.member).map_err(invalid)?;
        let work = WorkItemId::new(request.work.clone()).map_err(|e| invalid(e.to_string()))?;
        let scope = scope_of(&request.topics).map_err(invalid)?;
        let mut declaration =
            WorkDeclaration::grant(name.clone(), member.clone(), work.clone(), scope.clone())
                .map_err(|e| invalid(e.to_string()))?;
        if let Some(terms) = &request.terms {
            declaration = declaration
                .with_terms(terms.clone())
                .map_err(|e| invalid(e.to_string()))?;
        }

        let mut run = self.run.lock().await;
        run.hold_writer(mob)?;
        let entered = self.enter(&mut run, Some(&Load::of(mob))).await?;
        let facts = mob.work_register_host_facts();
        let seat_now = facts.seat_now(declaration.member());
        // Check fresh requests under the writer lock. Reading an old row
        // after its deadline remains legal and confers no authority.
        if request
            .terms
            .as_ref()
            .and_then(WorkDecisionTerms::deadline)
            .is_some_and(|end| chrono::Utc::now() >= end)
        {
            return Err(invalid("decision terms have expired".into()));
        }
        if let meerkat::WorkRegisterSeatAnswer::Seated(seat) = &seat_now {
            let holder =
                WorkOrderParty::mob_member(member, *seat).map_err(|e| invalid(e.to_string()))?;
            let mut incoming = WorkDeclaredGrant::new(name, holder, work, scope)
                .map_err(|e| invalid(e.to_string()))?;
            if let Some(terms) = &request.terms {
                incoming = incoming
                    .with_terms(terms.clone())
                    .map_err(|e| invalid(e.to_string()))?;
            }
            if entered.rows.iter().any(|(_, row)| {
                matches!(&row.content,
                WorkDeclaredContent::Grant(other) if incoming.conflicts_with(other))
            }) {
                return Err(invalid("overlapping member grants with decision terms require withdrawal of the prior grant".into()));
            }
        }
        let slot_seat_ended = Self::slot_seat_ended(&run, &facts, &declaration)?;
        let answer = run
            .rows
            .declare(
                &declaration,
                seat_now,
                slot_seat_ended,
                WorkSeatEndFact::CannotTell,
            )
            .map_err(fault)?;
        match answer {
            Ok(WorkDeclaredDeclareAnswer::Unchanged { row }) => entered
                .rows
                .iter()
                .find_map(|(stored, typed)| match stored {
                    StoredRow::Grant(grant) if *typed == row => Some(grant.clone()),
                    _ => None,
                })
                .map(|grant| (grant, DeclarationOutcome::Unchanged))
                .ok_or_else(|| unread_answer("a declaration that changes nothing")),
            Ok(WorkDeclaredDeclareAnswer::WriteRequested(write)) => {
                let Some(WorkDeclaredRow {
                    content: WorkDeclaredContent::Grant(made),
                    generation,
                    ..
                }) = write.made.clone()
                else {
                    return Err(unread_answer("the declaration of a grant"));
                };
                let Some(seat) = made.holder().seat() else {
                    return Err(unread_answer("the declaration of a grant"));
                };
                let stored = StoredGrant {
                    mob: mob.mob_id().as_str().to_string(),
                    name: request.name.clone(),
                    generation,
                    member: request.member.clone(),
                    seat: StoredSeat::of(seat),
                    work: request.work.clone(),
                    // Topics are a set: the row keeps them in the scope's
                    // own order.
                    topics: made
                        .scope()
                        .topics()
                        .map(|topic| topic.as_str().to_string())
                        .collect(),
                    terms: made.terms().cloned().map(Box::new),
                    declared_at: now(),
                };
                let made = StoredRow::Grant(stored.clone());
                let end = run.write(&write, &entered.rows, Some(&made)).await?;
                match end.outcome {
                    WorkDeclaredWriteOutcome::Written => Ok((stored, DeclarationOutcome::Applied)),
                    WorkDeclaredWriteOutcome::NotWritten => {
                        Err(DeclarationRefusal::Fault(end.detail))
                    }
                    _ => Err(DeclarationRefusal::RecordOutcomeNotKnown {
                        detail: end.detail,
                        state: GRANT_WRITE_NOT_KNOWN,
                    }),
                }
            }
            Ok(_) => Err(unread_answer("the declaration of a grant")),
            Err(refusal) => Err(entered.refused(
                refusal,
                &request.member,
                DeclarationRefusal::NameInUse {
                    name: request.name.clone(),
                },
            )),
        }
    }

    async fn record_succession(
        &self,
        mob: &MobHandle,
        request: &SuccessionRequest,
    ) -> Result<(StoredSuccession, DeclarationOutcome), DeclarationRefusal> {
        // The request's values build before anything is read or written.
        let invalid = DeclarationRefusal::Invalid;
        let Some(earlier) = StoredParty::of(&request.earlier) else {
            return Err(invalid(
                "the earlier party is the other side of an exchange, which holds no \
                 responsibility here"
                    .to_string(),
            ));
        };
        let declaration = WorkDeclaration::succession(
            WorkItemId::new(request.work.clone()).map_err(|e| invalid(e.to_string()))?,
            request.earlier.clone(),
            member_key(mob.mob_id(), &request.later_member).map_err(invalid)?,
            request.basis.basis(),
        )
        .map_err(|e| invalid(e.to_string()))?;

        let mut run = self.run.lock().await;
        run.hold_writer(mob)?;
        let entered = self.enter(&mut run, Some(&Load::of(mob))).await?;
        let facts = mob.work_register_host_facts();
        let seat_now = facts.seat_now(declaration.member());
        let slot_seat_ended = Self::slot_seat_ended(&run, &facts, &declaration)?;
        // The raw fact a succession that rests on the earlier seat's end
        // stands on, read in the step that declares. The machine decides
        // on it.
        let earlier_seat = if declaration.rests_on_seat_end() {
            facts.seat_end_fact(&request.earlier)
        } else {
            WorkSeatEndFact::CannotTell
        };
        let answer = run
            .rows
            .declare(&declaration, seat_now, slot_seat_ended, earlier_seat)
            .map_err(fault)?;
        match answer {
            Ok(WorkDeclaredDeclareAnswer::Unchanged { row }) => entered
                .rows
                .iter()
                .find_map(|(stored, typed)| match stored {
                    StoredRow::Succession(succession) if *typed == row => Some(succession.clone()),
                    _ => None,
                })
                .map(|succession| (succession, DeclarationOutcome::Unchanged))
                .ok_or_else(|| unread_answer("a succession that changes nothing")),
            Ok(WorkDeclaredDeclareAnswer::WriteRequested(write)) => {
                let Some(made) = write.made.clone() else {
                    return Err(unread_answer("the record of a succession"));
                };
                let stored = StoredSuccession {
                    mob: mob.mob_id().as_str().to_string(),
                    work: request.work.clone(),
                    earlier,
                    later_member: request.later_member.clone(),
                    later_seat: StoredSeat::of(made.content.seat()),
                    basis: request.basis,
                    generation: made.generation,
                    used: false,
                    recorded_at: now(),
                };
                let made = StoredRow::Succession(stored.clone());
                let end = run.write(&write, &entered.rows, Some(&made)).await?;
                match end.outcome {
                    WorkDeclaredWriteOutcome::Written => Ok((stored, DeclarationOutcome::Applied)),
                    WorkDeclaredWriteOutcome::NotWritten => {
                        Err(DeclarationRefusal::Fault(end.detail))
                    }
                    _ => Err(DeclarationRefusal::RecordOutcomeNotKnown {
                        detail: end.detail,
                        state: SUCCESSION_WRITE_NOT_KNOWN,
                    }),
                }
            }
            Ok(_) => Err(unread_answer("the record of a succession")),
            Err(refusal) => Err(entered.refused(
                refusal,
                &request.later_member,
                DeclarationRefusal::AlreadyRecorded,
            )),
        }
    }

    /// Withdraw the row of `slot`; `None` where the request's values name
    /// no slot a row could stand in, which holds no row.
    async fn withdraw(
        &self,
        mob: &MobHandle,
        slot: Option<&WorkDeclaredSlot>,
        not_known: &'static str,
    ) -> Result<bool, DeclarationRefusal> {
        let mut run = self.run.lock().await;
        run.hold_writer(mob)?;
        let entered = self.enter(&mut run, Some(&Load::of(mob))).await?;
        let Some(slot) = slot else {
            return entered.refusal_of_a_change().map(|()| false);
        };
        match run.rows.withdraw(slot).map_err(fault)? {
            Ok(WorkDeclaredWithdrawAnswer::NothingToWithdraw) => Ok(false),
            Ok(WorkDeclaredWithdrawAnswer::WriteRequested(write)) => {
                let end = run.write(&write, &entered.rows, None).await?;
                match end.outcome {
                    WorkDeclaredWriteOutcome::Written => Ok(true),
                    WorkDeclaredWriteOutcome::NotWritten => {
                        Err(DeclarationRefusal::Fault(end.detail))
                    }
                    _ => Err(DeclarationRefusal::RecordOutcomeNotKnown {
                        detail: end.detail,
                        state: not_known,
                    }),
                }
            }
            Ok(_) => Err(unread_answer("a withdrawal")),
            Err(refusal) => Err(entered.refused(
                refusal,
                "",
                DeclarationRefusal::Fault(
                    "the declared rows machine refused a withdrawal as a name in use".to_string(),
                ),
            )),
        }
    }

    /// A take-over uses the succession of `slot` at `generation`, asked by
    /// the load `load` through its door ([`Uses`]). The record decides, not
    /// the load's table: the call enters as every other does (the record
    /// is read and the owed releases of the load's mob are settled), then
    /// the machine is given the use. A write it asks for is made in this
    /// section, the loads are brought to the image the write states and to
    /// the image its end leaves, and only then is the answer given: a load
    /// that is told "written" already names the row as used.
    ///
    /// The answer is the machine's, by Core's one mapping
    /// ([`WorkSuccessionUseAnswer::of_refused_use`],
    /// [`WorkSuccessionUseAnswer::of_write_end`]). A load this record does
    /// not write, and a fault of this section, are answered "not known":
    /// nothing was read for them.
    async fn use_succession(
        &self,
        load: &Load,
        slot: &WorkDeclaredSlot,
        generation: u64,
    ) -> WorkSuccessionUseAnswer {
        let mut run = self.run.lock().await;
        if !run.writes(load) {
            tracing::warn!(
                mob_id = %load.mob_id,
                "a load this host's record of the register's host facts does not write asked \
                 the use of a succession; it is answered as not known"
            );
            return WorkSuccessionUseAnswer::NotKnown;
        }
        let entered = match self.enter(&mut run, Some(load)).await {
            Ok(entered) => entered,
            Err(refusal) => {
                tracing::warn!(
                    mob_id = %load.mob_id,
                    detail = %refusal,
                    "the use of a succession did not reach the declared rows machine; it is \
                     answered as not known"
                );
                return WorkSuccessionUseAnswer::NotKnown;
            }
        };
        let write = match run.rows.use_succession(slot, generation) {
            Ok(Ok(WorkDeclaredUseAnswer::WriteRequested(write))) => write,
            Ok(Err(refusal)) => return WorkSuccessionUseAnswer::of_refused_use(refusal),
            Ok(Ok(_)) => {
                tracing::error!(
                    mob_id = %load.mob_id,
                    detail = %unread_answer("the use of a succession"),
                    "the use of a succession is answered as not known"
                );
                return WorkSuccessionUseAnswer::NotKnown;
            }
            Err(error) => {
                tracing::error!(
                    mob_id = %load.mob_id,
                    detail = %fault(error),
                    "the use of a succession is answered as not known"
                );
                return WorkSuccessionUseAnswer::NotKnown;
            }
        };
        match run.write(&write, &entered.rows, None).await {
            Ok(end) => {
                if !matches!(end.outcome, WorkDeclaredWriteOutcome::Written) {
                    tracing::warn!(
                        mob_id = %load.mob_id,
                        detail = %end.detail,
                        "the write of the use of a succession did not answer that it was made"
                    );
                }
                WorkSuccessionUseAnswer::of_write_end(end.outcome)
            }
            Err(refusal) => {
                tracing::error!(
                    mob_id = %load.mob_id,
                    detail = %refusal,
                    "the end of the write of the use of a succession was not taken by the \
                     declared rows machine; the use is answered as not known"
                );
                WorkSuccessionUseAnswer::NotKnown
            }
        }
    }

    async fn read(&self, mob: &MobHandle) -> Result<DeclaredView, DeclarationRefusal> {
        let mut run = self.run.lock().await;
        let retention = run.record.retention();
        // A read answers whether or not this record writes the load the
        // request names. Where it does not, that load is asked nothing:
        // what it would say of a row is the word of a load that may be
        // over, so each row is shown as not declared in it.
        let load = Load::of(mob);
        let _ = run.hold_writer(mob);
        let written = run.writes(&load);
        let entered = self.enter(&mut run, Some(&load)).await?;
        let mob_id = mob.mob_id().as_str();
        let facts = mob.work_register_host_facts();
        let mut grants = Vec::new();
        let mut successions = Vec::new();
        for (stored, row) in &entered.rows {
            if row.content.mob() != mob_id {
                continue;
            }
            let standing = if written {
                standing_at_the_door(&facts, row)
            } else {
                Standing::NotKnown("not_declared_in_this_load")
            };
            match stored {
                StoredRow::Grant(grant) => grants.push((grant.clone(), standing)),
                StoredRow::Succession(succession) => {
                    successions.push((succession.clone(), standing));
                }
            }
        }
        Ok(DeclaredView {
            revision: entered.revision,
            retention,
            declares: match entered.speaking {
                WorkDeclaredSpeaking::Speaks => Some(true),
                WorkDeclaredSpeaking::DoesNotSpeak => Some(false),
                _ => None,
            },
            unreadable: entered.unreadable,
            grants,
            successions,
        })
    }
}

/// Whether a row that stands as `standing` in its mob's load has a seat
/// that is KNOWN to have ended: the one standing that frees the row's slot
/// for another authority. A row in force, a used row, a candidate launch's
/// row, a row whose standing is not known and a row of a member the mob
/// merely does not seat at this moment (its retirement is under way, its
/// session binding is away) do not: nothing was read that ended the seat.
fn seat_known_ended(standing: MobWorkDeclaredRowStanding) -> bool {
    standing == MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::SeatEnded)
}

/// How `row` stands in the load `facts` answer for, in the door's words.
/// The standing is the mob's own one reading of the row; nothing here
/// derives it another way. Where that reading is "not known" the door adds
/// which reading was not made: the member's seat (the roster was being
/// changed), or the load's own image of the row (no image was brought to
/// the load, a write of the record is open over the row, or its release is
/// owed).
fn standing_at_the_door(facts: &MobWorkRegisterHostFacts, row: &WorkDeclaredRow) -> Standing {
    match facts.declared_row_standing(row) {
        MobWorkDeclaredRowStanding::InForce => Standing::InForce,
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::SeatEnded) => {
            Standing::NotInForce("seat_ended")
        }
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::MemberNotSeated) => {
            Standing::NotInForce("member_not_seated")
        }
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::CandidateLaunch) => {
            Standing::NotInForce("candidate_launch")
        }
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::Expired) => {
            Standing::NotInForce("expired")
        }
        MobWorkDeclaredRowStanding::NotInForce(MobWorkDeclaredRowNotInForce::Used) => {
            Standing::NotInForce("used")
        }
        // "Not known", and a standing this release does not know.
        _ => {
            if matches!(
                facts.seat_end_fact(row.content.member()),
                WorkSeatEndFact::NotKnown
            ) {
                Standing::NotKnown("seat_not_known")
            } else {
                Standing::NotKnown("not_declared_in_this_load")
            }
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn seat(generation: u64) -> StoredSeat {
        StoredSeat {
            mob_incarnation: "8c0e7d4e-6a57-4c44-9d0e-3a7c3d5b7f10"
                .parse()
                .expect("an incarnation id"),
            member_generation: generation,
        }
    }

    fn a_document() -> StoredDocument {
        StoredDocument {
            format: DOCUMENT_FORMAT,
            revision: 3,
            grants: vec![StoredGrant {
                mob: "ops".to_string(),
                name: "review lead".to_string(),
                generation: 2,
                member: "chair".to_string(),
                seat: seat(1),
                work: "item-1".to_string(),
                topics: vec!["budget".to_string(), "scope".to_string()],
                terms: None,
                declared_at: "2026-12-01T00:00:00.000Z".to_string(),
            }],
            successions: vec![StoredSuccession {
                mob: "ops".to_string(),
                work: "item-1".to_string(),
                earlier: StoredParty {
                    owner_kind: "agent".to_string(),
                    owner_id: "mob/ops/agent/liaison".to_string(),
                    seat: Some(seat(1)),
                },
                later_member: "liaison".to_string(),
                later_seat: seat(2),
                basis: StoredBasis::SeatEnded,
                generation: 3,
                used: false,
                recorded_at: "2026-12-01T00:00:00.000Z".to_string(),
            }],
        }
    }

    #[test]
    fn a_misplaced_delegation_end_cannot_be_lost_from_a_convention() {
        let mut scope = serde_json::json!({
            "topics":["pricing"],
            "terms":{
                "authority":{"kind":"agent_convention"},
                "subject":{"kind":"topic","id":"pricing"},
                "duration":"standing",
                "review_at":"2099-01-01T00:00:00Z"
            }
        });
        assert!(GrantRequest::parse_scope(&scope).is_ok());
        scope["terms"]["authority"]["grant_ends_at"] = serde_json::json!("2030-01-01T00:00:00Z");
        assert!(GrantRequest::parse_scope(&scope).is_err());
    }

    #[test]
    fn historical_terms_remain_readable_and_a_reader_that_drops_them_refuses_the_record() {
        let mut document = a_document();
        let bare = serde_json::to_value(&document).expect("bare grant");
        assert!(bare["grants"][0].get("terms").is_none());
        let terms = serde_json::from_value::<WorkDecisionTerms>(serde_json::json!({
            "authority":{"kind":"agent_convention"},
            "subject":{"kind":"topic","id":"budget"},
            "duration":"standing",
            "review_at":"2020-01-01T00:00:00Z"
        }))
        .expect("finite convention");
        document.grants[0].terms = Some(Box::new(terms.clone()));
        let text = encode(&document).expect("record");
        let restored = decode(&text).expect("read");
        let row = restored.grants[0].row().expect("historical row");
        let WorkDeclaredContent::Grant(grant) = row.content else {
            panic!("grant");
        };
        assert_eq!(grant.terms(), Some(&terms));
        let read = serde_json::from_str(&text).expect("document");
        assert!(
            not_written(&read, &bare, "")
                .expect("unknown member")
                .contains("grants[0].terms")
        );
        document.grants[0].terms.as_mut().expect("terms").authority =
            meerkat::WorkDecisionAuthority::HostDeclaration;
        assert!(document.grants[0].row().is_err());
    }

    /// What this release writes, it reads back as the same document, and
    /// each row builds the register's typed row: the grant under the
    /// operator's name at its generation, held by the member in the
    /// recorded seat, and the succession's two parties with exactly the
    /// recorded seats, used or not as stored.
    #[test]
    fn a_written_record_reads_back_and_builds_its_rows() {
        let document = a_document();
        let text = encode(&document).expect("the stored form");
        assert_eq!(decode(&text).expect("the document"), document);

        let row = document.grants[0].row().expect("a grant builds");
        assert_eq!(row.generation, 2);
        assert!(!row.used);
        let WorkDeclaredContent::Grant(grant) = &row.content else {
            panic!("a grant row builds a grant: {row:?}");
        };
        assert_eq!(grant.name().as_str(), "review lead");
        assert_eq!(
            grant
                .reference_at(row.generation)
                .expect("a reference")
                .as_str(),
            "review lead@2"
        );
        assert_eq!(document.grants[0].reference(), "review lead@2");
        assert_eq!(grant.holder().seat(), Some(seat(1).seat()));
        assert_eq!(
            grant.holder().owner_key().map(WorkOwnerKey::canonical),
            Some("agent:mob/ops/agent/chair".to_string())
        );
        assert_eq!(row.content.mob(), "ops");

        let row = document.successions[0].row().expect("a succession builds");
        assert_eq!(row.generation, 3);
        assert!(!row.used);
        let WorkDeclaredContent::Succession(succession) = &row.content else {
            panic!("a succession row builds a succession: {row:?}");
        };
        assert_eq!(succession.earlier().seat(), Some(seat(1).seat()));
        assert_eq!(succession.later().seat(), Some(seat(2).seat()));
        assert_eq!(
            StoredParty::of(succession.earlier()).as_ref(),
            Some(&document.successions[0].earlier),
            "the earlier party is rebuilt to exactly the stored key and seat"
        );

        let mut used = document.successions[0].clone();
        used.used = true;
        assert!(used.row().expect("a used succession builds").used);
    }

    /// A stored record of another format, with a member this release does
    /// not know, with a null where it writes none, without a member it
    /// always writes, or with more rows than a record may hold is not
    /// read: each is refused in its own words.
    #[test]
    fn a_record_this_release_did_not_write_is_refused() {
        let good = serde_json::to_value(a_document()).expect("a value");

        let mut other_format = good.clone();
        other_format["format"] = serde_json::json!(2);
        let refused = decode(&other_format.to_string()).expect_err("another format");
        assert!(refused.contains("format"), "{refused}");

        let mut unknown_member = good.clone();
        unknown_member["grants"][0]["every_seat"] = serde_json::json!(true);
        let refused = decode(&unknown_member.to_string()).expect_err("an unknown member");
        assert!(
            refused.contains("does not know") && refused.contains("grants[0].every_seat"),
            "{refused}"
        );

        // Only a succession is used: a grant that says so holds a member
        // this release does not write.
        let mut a_used_grant = good.clone();
        a_used_grant["grants"][0]["used"] = serde_json::json!(false);
        let refused = decode(&a_used_grant.to_string()).expect_err("a used grant");
        assert!(refused.contains("grants[0].used"), "{refused}");

        // A succession always says whether it is used, and at which
        // generation it was recorded.
        for member in ["used", "generation"] {
            let mut without = good.clone();
            without["successions"][0]
                .as_object_mut()
                .expect("a succession row")
                .remove(member);
            assert!(
                decode(&without.to_string()).is_err(),
                "a succession without `{member}` is not read"
            );
        }

        let mut a_null = good;
        a_null["successions"][0]["earlier"]["seat"] = serde_json::Value::Null;
        let refused = decode(&a_null.to_string()).expect_err("a null");
        assert!(refused.contains("null"), "{refused}");

        let mut too_many = a_document();
        let row = too_many.grants[0].clone();
        too_many.grants = (0..=MAX_DECLARED_GRANTS)
            .map(|at| StoredGrant {
                name: format!("grant-{at}"),
                ..row.clone()
            })
            .collect();
        let refused =
            decode(&encode(&too_many).expect("the stored form")).expect_err("too many rows");
        assert!(refused.contains("more rows"), "{refused}");
    }

    /// A row that no longer builds says what does not: a name that could
    /// be read as another generation, a scope with no topic, a seat on an
    /// owner that is no mob member.
    #[test]
    fn a_row_that_builds_nothing_says_so() {
        let document = a_document();

        let mut named_with_a_generation = document.grants[0].clone();
        named_with_a_generation.name = "review@7".to_string();
        assert!(named_with_a_generation.row().is_err());

        let mut no_topic = document.grants[0].clone();
        no_topic.topics.clear();
        assert!(no_topic.row().is_err());

        let mut a_seated_principal = document.successions[0].clone();
        a_seated_principal.earlier.owner_kind = "principal".to_string();
        a_seated_principal.earlier.owner_id = "operator".to_string();
        assert!(a_seated_principal.row().is_err());

        let mut an_unseated_principal = a_seated_principal;
        an_unseated_principal.earlier.seat = None;
        assert!(an_unseated_principal.row().is_ok());
    }

    /// Every name the door admits is a name the reference's own format
    /// takes, at every generation: the longest name the door admits has a
    /// reference at the greatest generation a record can reach, and the
    /// door refuses the `@` the format itself would take.
    #[test]
    fn every_name_the_door_admits_has_a_reference_at_every_generation() {
        let longest = "n".repeat(MAX_GRANT_NAME_BYTES);
        assert!(is_a_grant_name(&longest));
        assert!(!is_a_grant_name(&"n".repeat(MAX_GRANT_NAME_BYTES + 1)));
        assert!(!is_a_grant_name("review@7"));
        assert!(!is_a_grant_name(" review"));
        assert!(!is_a_grant_name(""));

        let mut row = a_document().grants[0].clone();
        row.name = longest.clone();
        row.generation = u64::MAX;
        let typed = row.row().expect("the longest name builds a row");
        let WorkDeclaredContent::Grant(grant) = &typed.content else {
            panic!("a grant row builds a grant: {typed:?}");
        };
        let reference = grant
            .reference_at(u64::MAX)
            .expect("the longest name has a reference at the greatest generation");
        assert_eq!(reference.as_str(), format!("{longest}@{}", u64::MAX));
        assert_eq!(reference.as_str(), row.reference());
    }

    /// What a reading of whether the launch speaks hands the machine: what
    /// the mob answered where it answered, and "not read" for every
    /// reading that was not made, whatever its error.
    #[test]
    fn a_reading_that_was_not_made_is_not_read_as_does_not_speak() {
        assert_eq!(
            speaking_of(Ok(CompositionAuthority::Authoritative)),
            WorkDeclaredSpeaking::Speaks
        );
        assert_eq!(
            speaking_of(Ok(CompositionAuthority::NonAuthoritative)),
            WorkDeclaredSpeaking::DoesNotSpeak
        );
        assert_eq!(
            speaking_of(Err(MobError::Internal(
                "a reading that could not be made".to_string()
            ))),
            WorkDeclaredSpeaking::NotRead
        );
    }

    /// A name is free for another authority only where the seat of the row
    /// that stands under it is known to have ended. A member the mob merely
    /// does not seat at this moment keeps the name: its seat may stand
    /// again, and nothing was read that ended it.
    #[test]
    fn a_name_is_free_only_where_the_rows_seat_is_known_to_have_ended() {
        use MobWorkDeclaredRowNotInForce as Reason;
        use MobWorkDeclaredRowStanding as Standing;

        assert!(seat_known_ended(Standing::NotInForce(Reason::SeatEnded)));
        for kept in [
            Standing::InForce,
            Standing::NotKnown,
            Standing::NotInForce(Reason::MemberNotSeated),
            Standing::NotInForce(Reason::CandidateLaunch),
            Standing::NotInForce(Reason::Used),
        ] {
            assert!(
                !seat_known_ended(kept),
                "{kept:?} reads no end of the seat: the name is not free"
            );
        }
    }

    /// A host's record kept in memory.
    struct Kept(Arc<std::sync::Mutex<Option<String>>>);

    impl Kept {
        fn text(&self) -> Option<String> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    #[async_trait::async_trait]
    impl DeclaredRecord for Kept {
        fn retention(&self) -> Option<RecordRetention> {
            Some(RecordRetention::Durable)
        }

        async fn read(&self) -> Result<Option<String>, String> {
            Ok(self.text())
        }

        async fn write(&self, document: &str) -> Result<(), String> {
            *self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(document.to_string());
            Ok(())
        }
    }

    /// What stands under each mob's id, as a row says it.
    #[derive(Default)]
    struct Standings(std::sync::Mutex<BTreeMap<String, WorkDeclaredMobStanding>>);

    impl Standings {
        fn say(&self, mob_id: &str, standing: WorkDeclaredMobStanding) {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(mob_id.to_string(), standing);
        }
    }

    #[async_trait::async_trait]
    impl HostedMobStandings for Standings {
        async fn standing_of(&self, mob_id: &str) -> WorkDeclaredMobStanding {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(mob_id)
                .copied()
                .unwrap_or(WorkDeclaredMobStanding::NotKnown)
        }
    }

    /// The rows of a mob that has ended leave the record by what stands
    /// under the mob's id, and by nothing else.
    ///
    /// At the first read of a run a release is asked for every mob and
    /// incarnation the record's rows name: the rows of an incarnation
    /// another incarnation stands in the place of leave; the rows of the
    /// incarnation that stands stay; where it cannot be read what stands
    /// the rows stay on record and their release is owed. An owed release
    /// is asked again at the next call and takes the rows out once no mob
    /// is read to stand. A release with a mob takes the rows of the
    /// incarnation it names, and every row under the id where it names
    /// none; a second one finds nothing and writes nothing.
    #[tokio::test]
    async fn rows_leave_the_record_by_what_stands_under_their_mobs_id() {
        let ended = seat(1).mob_incarnation;
        let later: MobIncarnationId = "1f0b7a52-0c2e-4b61-8a43-5d9e6c7b8a90"
            .parse()
            .expect("an incarnation id");
        let mut document = a_document();
        let mut of_the_later_mob = document.grants[0].clone();
        of_the_later_mob.name = "later".to_string();
        of_the_later_mob.seat.mob_incarnation = later;
        let mut of_another_mob = document.grants[0].clone();
        of_another_mob.mob = "desk".to_string();
        let mut of_a_third_mob = document.grants[0].clone();
        of_a_third_mob.mob = "yard".to_string();
        document.grants.push(of_the_later_mob.clone());
        document.grants.push(of_another_mob.clone());
        document.grants.push(of_a_third_mob.clone());
        let kept = Arc::new(std::sync::Mutex::new(Some(
            encode(&document).expect("the document is written"),
        )));
        let record = Kept(Arc::clone(&kept));
        let stored = || decode(&record.text().expect("a record")).expect("the record reads");
        // The grants of a stored document by mob and name: a record the
        // machine asked to be written holds its rows in the machine's own
        // order.
        let grants_of = |document: &StoredDocument| {
            let mut grants = document.grants.clone();
            grants.sort_by(|one, other| (&one.mob, &one.name).cmp(&(&other.mob, &other.name)));
            grants
        };

        // A launch that speaks: the record reads so through its mob's
        // handle. What stands: under "ops" the later incarnation, under
        // "desk" it cannot be read, under "yard" the rows' own, and under
        // "nobody" no mob.
        let host = crate::unified_runtime::StoredHost::new();
        let launch = host.launch().await;
        let standings = Arc::new(Standings::default());
        standings.say("ops", WorkDeclaredMobStanding::Stands(later));
        standings.say("yard", WorkDeclaredMobStanding::Stands(ended));
        standings.say("nobody", WorkDeclaredMobStanding::NoMob);
        let standings_of_the_host: Arc<dyn HostedMobStandings> = standings.clone();
        let declarations = WorkRegisterDeclarations::over_record(
            Box::new(Kept(Arc::clone(&kept))),
            launch.mob_handle(),
            Arc::downgrade(&standings_of_the_host),
        );

        // The first call of the run, about a mob the record names nothing
        // for: its first read asks the releases.
        let released = declarations
            .release_rows_of_ended_mob("nobody", None)
            .await
            .expect("the release answers");
        assert_eq!(released, ReleasedRows::Kept);
        let after = stored();
        assert_eq!(
            grants_of(&after),
            vec![
                of_another_mob.clone(),
                of_the_later_mob.clone(),
                of_a_third_mob.clone()
            ],
            "the grant of the ended incarnation of ops left; the others stay"
        );
        assert!(
            after.successions.is_empty(),
            "the succession of the ended incarnation of ops left"
        );
        assert_eq!(after.revision, document.revision + 1);

        // The release of the desk's rows is owed: asked again, it stays
        // owed while it cannot be read what stands, and writes nothing.
        let released = declarations
            .release_rows_of_ended_mob("desk", Some(ended))
            .await
            .expect("the release answers");
        assert_eq!(released, ReleasedRows::Owed);
        assert_eq!(stored(), after, "an owed release writes nothing");

        // No mob is read to stand under the desk's id: the next call takes
        // the owed rows out before its own input.
        standings.say("desk", WorkDeclaredMobStanding::NoMob);
        let released = declarations
            .release_rows_of_ended_mob("nobody", None)
            .await
            .expect("the release answers");
        assert_eq!(released, ReleasedRows::Kept);
        let after = stored();
        assert_eq!(
            grants_of(&after),
            vec![of_the_later_mob.clone(), of_a_third_mob.clone()]
        );
        assert_eq!(after.revision, document.revision + 2);

        // A release that names the incarnation that stands keeps its rows.
        let released = declarations
            .release_rows_of_ended_mob("ops", Some(later))
            .await
            .expect("the release answers");
        assert_eq!(released, ReleasedRows::Kept);
        assert_eq!(stored(), after);

        // No mob stands under the yard's id any more, and the caller does
        // not know which incarnation ended: every row under the id goes. A
        // second release finds nothing and writes nothing.
        standings.say("yard", WorkDeclaredMobStanding::NoMob);
        let released = declarations
            .release_rows_of_ended_mob("yard", None)
            .await
            .expect("the release is written");
        assert_eq!(released, ReleasedRows::TakenOut(1));
        let after = stored();
        assert_eq!(after.grants, vec![of_the_later_mob]);
        assert_eq!(after.revision, document.revision + 3);
        let released = declarations
            .release_rows_of_ended_mob("yard", None)
            .await
            .expect("nothing to release");
        assert_eq!(released, ReleasedRows::Kept);
        assert_eq!(
            stored(),
            after,
            "a release that finds nothing writes nothing"
        );

        drop(declarations);
        tokio::time::timeout(std::time::Duration::from_secs(30), launch.shutdown())
            .await
            .expect("the launch shuts down");
    }
}
