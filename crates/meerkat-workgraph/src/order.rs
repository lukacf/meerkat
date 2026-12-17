//! Native work orders: the record, its vocabularies, the bound actor and the
//! input digest.
//!
//! A work order is a versioned agreement between two parties about one work
//! item: an *offerer* offers, the *intended acceptor* accepts or declines, and
//! the acceptor closes the order with evidence. An order is a record of its
//! own beside the [`WorkItem`](crate::WorkItem): it adds no value to any
//! existing WorkGraph vocabulary and no field to the item.
//!
//! This module holds types only. The service that acts on them is
//! `order_service.rs` (what a host binds and what a caller may ask), their
//! storage is `order_store.rs` (the one commit and the reads) and the rule
//! of which input is legal in which state is `order_lifecycle.rs`. Every
//! public item here is exported at the crate root. The names are those of
//! an unreleased surface: until the first release that carries them, a
//! vocabulary here may still change on purpose.
//!
//! # What the host binds, and what an agent can never supply
//!
//! * **The acting party.** Every order input is made by a [`WorkActor`]. The
//!   host builds it from facts it already holds (a member's host-set binding
//!   and the seat that member is built in, an authenticated principal, a
//!   declared exchange) and binds it on the service. `WorkActor` has no
//!   `Deserialize`, no `Serialize` and no JSON schema, so no tool argument,
//!   wire shape or stored record can produce one. What a record keeps of an
//!   actor is a [`WorkActorRecord`], which is provenance and grants nothing.
//! * **The seat a local party is pinned to.** A request names an intended
//!   acceptor by its owner key only. The commit pins its [`WorkMemberSeat`]:
//!   the incarnation of the mob and the member's own incarnation within it.
//!   A member of the same name in another seat (the mob created again, or
//!   the member reset, respawned or spawned again) is another party, and is
//!   neither the intended acceptor nor the holder.
//! * **The authority a decision stood on.** [`WorkAuthorityBasis`] is stamped
//!   by the host-side commit. A request type has no field for it.
//! * **The input key of an agent's call.** A [`WorkAdmissionKey`] for an
//!   agent's tool call comes from the runtime's own identity of that call,
//!   never from the call's arguments.
//!
//! An agent supplies only *content*: which item, to whom, on what terms, with
//! which evidence. The intended acceptor it names designates a target and
//! grants nothing; acceptance is checked against the bound actor.
//!
//! # `#[non_exhaustive]` in this module
//!
//! Every public enum and struct here is `#[non_exhaustive]`, and so is every
//! struct-like variant of those enums, so that neither a later value nor a
//! later field is a source break for a caller. The reason is this crate's
//! own history: `WorkStatus` and `WorkGraphEventKind` were published
//! exhaustive, and adding a value to either is now a break for every
//! consumer. Records are read through their public fields; requests and the
//! other caller-built types have constructors.

mod files;
pub use files::{WorkOrderFileAuthority, WorkOrderFileResult, WorkOrderFiles};

use std::collections::BTreeSet;
use std::fmt;

use chrono::{DateTime, Timelike, Utc};
use meerkat_core::service::MobIncarnationId;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::WorkGraphError;
use crate::types::{
    MAX_WORK_CLAIM_LEASE_SECONDS, WorkAdmission, WorkAdmissionKey, WorkItemId, WorkNamespace,
    WorkOwnerKey, WorkOwnerKind, WorkStatus,
};

/// Host operation on an order and its current subject under the store's
/// write exclusion. This callback must never re-enter the store.
pub type WorkOrderSubjectVisit =
    Box<dyn FnOnce(&WorkOrder, &crate::WorkItem, DateTime<Utc>) + Send>;

/// The order contract version this release speaks and writes.
///
/// Every order records the protocol it was offered under. An acceptor that
/// does not speak an offered protocol declines with
/// [`WorkOrderReasonCode::ProtocolUnsupported`]; that decline path is how two
/// parties on different releases stay correct.
pub const WORK_ORDER_PROTOCOL: u32 = 1;

/// Domain string of the order input digest. It is hashed first, followed by
/// one zero byte and the canonical body; see
/// [`OfferWorkOrderRequest::input_digest`].
pub const WORK_ORDER_INPUT_DIGEST_DOMAIN: &str = "meerkat-workgraph.order-input.v1";

/// The form of the order input digest, written at the front of every digest
/// this module makes (`v1:sha256:<hex>`).
///
/// A stored digest therefore says which form made it. A later release that
/// changes what is hashed gives its form another name and keeps this one:
/// to classify a replay it computes the incoming request under the form the
/// STORED digest names, so a digest recorded by one release still classifies
/// a replay under the next. What a form's name may be is stated where a
/// stored digest is read, [`WorkOrderDigestForm::of_stored`]: a later form
/// keeps to that limit, since this build reads a name outside it as
/// malformed.
pub const WORK_ORDER_INPUT_DIGEST_FORM: &str = "v1";

/// A form of the order input digest that this build can compute.
///
/// The form is the first segment of a digest's text. A stored digest is
/// never compared as bare text: it is read with [`Self::of_stored`], which
/// names its form or refuses it, and the incoming request is then hashed in
/// that form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkOrderDigestForm {
    /// SHA-256 over the domain string, one zero byte and the canonical body
    /// that [`OfferWorkOrderRequest::input_digest`] describes.
    V1,
}

impl WorkOrderDigestForm {
    /// The form this build writes.
    pub const CURRENT: Self = Self::V1;

    /// The form's name, as it stands at the front of a digest.
    pub const fn name(self) -> &'static str {
        match self {
            Self::V1 => WORK_ORDER_INPUT_DIGEST_FORM,
        }
    }

    /// Read the form of a stored digest.
    ///
    /// A digest is three parts, `<form>:<hash name>:<digits>`, and the form's
    /// name is read first. A name, the form's and the hash's alike, is one to
    /// 16 characters, each an ASCII lowercase letter or an ASCII digit: no
    /// hyphen and no other character. Every later form keeps the three parts
    /// and that limit, since this build reads a text outside them as
    /// malformed and not as a form it does not know. This build writes
    /// `<form>:sha256:<64 lowercase hexadecimal digits>`, and under a form it
    /// knows the text must be exactly that. A form this build does not know
    /// is [`WorkOrderError::DigestFormUnknown`], whatever its hash and its
    /// digits are: the record was written by a release that hashes
    /// differently, and this build can call a request under that key neither
    /// a replay nor a conflict. Text with no form, or not of those three
    /// parts at all, is [`WorkOrderError::DigestMalformed`].
    pub fn of_stored(stored: &str) -> Result<Self, WorkOrderError> {
        let malformed = || WorkOrderError::DigestMalformed;
        // A name is a short run of lowercase letters and digits; anything
        // else in its place is not a form this or any release wrote.
        let is_name = |name: &str| {
            !name.is_empty()
                && name.len() <= 16
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        };
        let (form, rest) = stored.split_once(':').ok_or_else(malformed)?;
        let (hash, digits) = rest.split_once(':').ok_or_else(malformed)?;
        if !is_name(form) || !is_name(hash) || digits.is_empty() {
            return Err(malformed());
        }
        if form != Self::V1.name() {
            return Err(WorkOrderError::DigestFormUnknown {
                form: form.to_string(),
            });
        }
        let well_formed = hash == "sha256"
            && digits.len() == 64
            && digits
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if well_formed {
            Ok(Self::V1)
        } else {
            Err(malformed())
        }
    }
}

/// Maximum byte length of a note on order terms or on a reason.
pub const WORK_ORDER_NOTE_MAX_BYTES: usize = 4096;

/// Maximum byte length of a proposed item's title.
pub const WORK_ORDER_TITLE_MAX_BYTES: usize = 512;

/// Maximum byte length of a proposed item's description.
pub const WORK_ORDER_DESCRIPTION_MAX_BYTES: usize = 16 * 1024;

/// Maximum byte length of an evidence id, an evidence kind or an evidence
/// digest named by a closure.
pub const WORK_ORDER_EVIDENCE_TEXT_MAX_BYTES: usize = 1024;

/// Maximum byte length of a [`WorkOrderId`], a [`WorkExchangeId`], a
/// [`WorkCounterpartPartyRef`] or a [`WorkCounterpartOrderRef`].
pub const WORK_ORDER_REF_MAX_BYTES: usize = 256;

const fn any_char(_: char) -> bool {
    true
}

const fn exchange_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

/// Canonical text: non-empty, no surrounding whitespace, no control
/// character, at most `max_bytes`, every character admitted by `admits`.
/// Rejected, never trimmed, so two caller strings cannot collapse onto one
/// identity.
fn canonical_text(
    label: &str,
    value: String,
    max_bytes: usize,
    admits: fn(char) -> bool,
) -> Result<String, WorkGraphError> {
    if value.is_empty()
        || value.trim() != value
        || value.len() > max_bytes
        || value.chars().any(|c| c.is_control() || !admits(c))
    {
        return Err(WorkGraphError::InvalidInput(format!(
            "{label} must be canonical non-empty text of at most {max_bytes} bytes"
        )));
    }
    Ok(value)
}

/// Free text a caller may leave out: when present it is not empty and holds
/// at most `max_bytes`. An empty text is refused, not read as absent, so an
/// absent text and a present one never have one meaning and two digests.
fn optional_text(label: &str, text: Option<&str>, max_bytes: usize) -> Result<(), WorkGraphError> {
    match text {
        Some(text) if text.is_empty() || text.len() > max_bytes => {
            Err(WorkGraphError::InvalidInput(format!(
                "{label} must be left out or hold between 1 and {max_bytes} bytes"
            )))
        }
        _ => Ok(()),
    }
}

/// Text a caller must give: not blank, at most `max_bytes`.
fn required_text(label: &str, text: &str, max_bytes: usize) -> Result<(), WorkGraphError> {
    if text.trim().is_empty() || text.len() > max_bytes {
        return Err(WorkGraphError::InvalidInput(format!(
            "{label} must not be blank and holds at most {max_bytes} bytes"
        )));
    }
    Ok(())
}

macro_rules! canonical_text_newtype {
    ($(#[$meta:meta])* $name:ident, $label:literal, $admits:expr) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(try_from = "String", into = "String")]
        #[non_exhaustive]
        pub struct $name(String);

        impl $name {
            /// Validate and wrap `value`. The text must already be canonical:
            /// it is refused, never trimmed or rewritten.
            pub fn new(value: impl Into<String>) -> Result<Self, WorkGraphError> {
                canonical_text($label, value.into(), WORK_ORDER_REF_MAX_BYTES, $admits).map(Self)
            }

            /// The validated text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = WorkGraphError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

canonical_text_newtype!(
    /// Identity of one work order within its realm and namespace.
    ///
    /// Minted by the service with [`WorkOrderId::generated`] when an offer
    /// commits. A caller never chooses it: an offer request has no id field,
    /// and a later input names the id the offer's receipt returned.
    WorkOrderId,
    "work order id",
    any_char
);

impl WorkOrderId {
    /// Mint a fresh id (`order_` followed by a time-ordered UUID).
    pub fn generated() -> Self {
        Self(format!("order_{}", Uuid::now_v7()))
    }
}

canonical_text_newtype!(
    /// Name of one host-declared exchange between two mobs.
    ///
    /// The host declares exchanges; this id only selects a declared row and
    /// grants nothing by itself. An agent may name one; whether the bound
    /// actor may use it is the host's check. Limited to ASCII letters,
    /// digits, `.`, `_` and `-`, so a party's canonical key stays
    /// unambiguous.
    WorkExchangeId,
    "work exchange id",
    exchange_id_char
);

canonical_text_newtype!(
    /// The other side's party in a declared exchange, as an opaque reference.
    ///
    /// Core never resolves it, never treats it as a local owner and never
    /// derives a permission from it. The host supplies it from its
    /// declaration.
    WorkCounterpartPartyRef,
    "work counterpart party reference",
    any_char
);

canonical_text_newtype!(
    /// The other side's order in a declared exchange, as an opaque reference.
    ///
    /// It names a record in another mob's graph. Core stores it for lookup
    /// and never reads that graph.
    WorkCounterpartOrderRef,
    "work counterpart order reference",
    any_char
);

/// The seat a local mob member is pinned to: one incarnation of the member
/// inside one incarnation of its mob.
///
/// Both values are minted by the mob runtime and set by the host on the
/// member's build; neither is ever taken from a request. `mob_incarnation`
/// changes when the mob is created again under the same id.
/// `member_generation` is the member's own incarnation counter within that
/// mob incarnation: a restart and a wake keep it, as does the replacement of
/// a placed member's carrier binding on its host; a reset or respawn of the
/// member, and a later member spawned under the same name, get the next one,
/// and no value repeats within a mob incarnation.
///
/// Two seats of the same owner key are different parties: a member of the
/// same name in another seat is neither the intended acceptor of an order
/// pinned to this one nor its holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkMemberSeat {
    /// The incarnation of the mob.
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub mob_incarnation: MobIncarnationId,
    /// The member's own incarnation within that mob incarnation.
    pub member_generation: u64,
}

impl WorkMemberSeat {
    /// The seat of generation `member_generation` in `mob_incarnation`.
    pub const fn new(mob_incarnation: MobIncarnationId, member_generation: u64) -> Self {
        Self {
            mob_incarnation,
            member_generation,
        }
    }
}

/// How a request names a party: by what the caller knows, with nothing the
/// host binds.
///
/// A designation selects a target and grants nothing. It has no seat and no
/// declaration generation: the commit pins those from host facts when it
/// makes the [`WorkOrderParty`] of the record, so neither appears in any
/// request shape and a caller cannot supply one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum WorkOrderDesignation {
    /// An owner in the order's own realm and namespace, by its owner key.
    #[non_exhaustive]
    Local {
        /// The owner key.
        key: WorkOwnerKey,
    },
    /// The declared other side of a host-declared exchange.
    #[non_exhaustive]
    Counterpart {
        /// The exchange. The host checks that the bound actor may use it.
        exchange: WorkExchangeId,
        /// The other side's party, opaque to Core.
        party_ref: WorkCounterpartPartyRef,
    },
}

impl WorkOrderDesignation {
    /// A local owner, by its key.
    pub const fn local(key: WorkOwnerKey) -> Self {
        Self::Local { key }
    }

    /// The declared counterpart of an exchange.
    pub const fn counterpart(exchange: WorkExchangeId, party_ref: WorkCounterpartPartyRef) -> Self {
        Self::Counterpart {
            exchange,
            party_ref,
        }
    }

    /// Whether this names an owner of this graph.
    pub const fn is_local(&self) -> bool {
        matches!(self, Self::Local { .. })
    }

    /// One unambiguous text key: `local:<kind>:<id>` or
    /// `counterpart:<exchange>:<party_ref>`. It is what the input digest
    /// hashes for a designated acceptor. It never equals the key of a pinned
    /// [`WorkOrderParty`], whose first segment holds an `@`.
    pub fn canonical(&self) -> String {
        match self {
            Self::Local { key } => format!("local:{}", key.canonical()),
            Self::Counterpart {
                exchange,
                party_ref,
            } => format!("counterpart:{exchange}:{party_ref}"),
        }
    }
}

/// What the host answered when the commit asked who stands behind a
/// designation.
///
/// The lookup itself is the host's: WorkGraph holds no roster and reads no
/// declaration. This is only the answer's shape, so that the pin is one
/// function with one outcome per answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkOrderPinFact {
    /// For a local owner key: the seat that now stands for it, or `None`
    /// when no seat stands (a member that is not seated, and every owner
    /// that is not a mob member).
    LocalSeat(Option<WorkMemberSeat>),
    /// For an exchange: the generation of its current declaration, or
    /// `None` when no declaration stands for the bound actor.
    ExchangeGeneration(Option<u64>),
}

impl WorkOrderDesignation {
    /// Pin this designation to what the host answered, making the party a
    /// record holds.
    ///
    /// A mob member with no standing seat is refused
    /// ([`WorkOrderRefusal::AcceptorNotSeated`]); an exchange with no
    /// standing declaration is refused
    /// ([`WorkOrderRefusal::AuthorityNotLive`]). An owner that is not a mob
    /// member is pinned with no seat. An answer of the wrong kind for the
    /// designation, or a seat for an owner that is not a mob member, is
    /// invalid input: the host asked the wrong question.
    pub fn pin(&self, fact: WorkOrderPinFact) -> Result<WorkOrderParty, WorkOrderError> {
        match (self, fact) {
            (Self::Local { key }, WorkOrderPinFact::LocalSeat(seat)) => {
                match (key.as_mob_agent().is_some(), seat) {
                    (true, Some(seat)) => Ok(WorkOrderParty::mob_member(key.clone(), seat)?),
                    (true, None) => Err(WorkOrderRefusal::AcceptorNotSeated.into()),
                    (false, None) => Ok(WorkOrderParty::local(key.clone())?),
                    (false, Some(_)) => Err(WorkGraphError::InvalidInput(
                        "a seat is pinned only on a mob member".to_string(),
                    )
                    .into()),
                }
            }
            (
                Self::Counterpart {
                    exchange,
                    party_ref,
                },
                WorkOrderPinFact::ExchangeGeneration(generation),
            ) => match generation {
                Some(generation) => Ok(WorkOrderParty::counterpart(
                    exchange.clone(),
                    generation,
                    party_ref.clone(),
                )),
                None => Err(WorkOrderRefusal::AuthorityNotLive.into()),
            },
            _ => Err(WorkGraphError::InvalidInput(
                "the host's answer is not about this kind of designation".to_string(),
            )
            .into()),
        }
    }
}

/// What the host answered when the commit of a new offer asked how the
/// offer's acceptor stands under the host's declaration, in this load of the
/// acceptor's mob.
///
/// As with [`WorkOrderPinFact`], the lookup is the host's: WorkGraph reads
/// no declaration and knows neither what an apply is nor whether a mob is
/// loaded. This is only the answer's shape. It has three answers a host
/// gives from a read of its declaration, and a fourth for a read it could
/// not make ([`WorkOfferApplyFact::NotKnown`]): "not applied" is a fact the
/// host read, "not known" is the absence of one, and a host never answers
/// the first in place of the second. It has no default and no absent form.
/// Where a commit has no answer of a host about an apply (it asked no
/// host, or it asked about an exchange, for which no apply is read), the
/// order service puts [`WorkOfferApplyFact::NotApplied`] in the answer's
/// place: that value is the service's own, and no answer of a host. It has
/// no wire form and is stored nowhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkOfferApplyFact {
    /// No declaration of this host names the acceptor. This is an answer
    /// the host gives knowing its table; a host that cannot read its
    /// declaration, or cannot tell, never gives it.
    NotDeclared,
    /// A declaration names the acceptor, and an operator's explicit apply
    /// made in this load pinned this seat for it.
    AppliedInThisLoad(WorkMemberSeat),
    /// A declaration names the acceptor and no such apply stands: the host
    /// read its record, and no apply made in this load reached a seat of
    /// the acceptor. It is also the answer for an apply made in an earlier
    /// load, and for an apply that ended without its answer.
    NotApplied,
    /// The host could not read what the answer stands on now. Nothing was
    /// read, so nothing is said about the acceptor: the offer is answered
    /// [`WorkOrderRefusal::AuthorityNotKnown`], writes nothing, and the
    /// same offer, under the same key, can be made again.
    NotKnown,
}

impl WorkOfferApplyFact {
    /// The member check of a new offer: whether an offer may be made to a
    /// mob member, from the seat the commit pinned for that member, the
    /// offerer the commit pinned and the host's answer.
    ///
    /// It admits on an apply to exactly the pinned seat, and on
    /// [`Self::NotDeclared`] only where the pinned offerer is no
    /// counterpart: the acceptor of an offer made by the other side of an
    /// exchange is a member a declaration names, so "not declared" cannot
    /// be true of it. Every other answer the host read is refused
    /// ([`WorkOrderRefusal::AuthorityNotLive`]), one value whatever
    /// refused. An answer the host could not read ([`Self::NotKnown`])
    /// decides nothing: it is refused
    /// [`WorkOrderRefusal::AuthorityNotKnown`], whatever the pinned seat
    /// and the offerer. It is asked only for an acceptor the commit pinned
    /// as a mob
    /// member, the one kind of party a declaration can name, and it is the
    /// same for an offer made here and an offer of an exchange.
    ///
    /// This is a pure comparison of two values a commit holds with the
    /// answer it was given. It proves nothing about whether the host tells
    /// the truth about its declarations or about the load: the seat's two
    /// numbers are equal across loads, so comparing seats tells a member
    /// placed again in another seat and nothing more, and "in this load"
    /// rests wholly on the host's answer. To admit here is this check's
    /// verdict only: every other check of the offer still decides, and for
    /// an offer of an exchange the exchange's own standing is a second
    /// condition at the same commit.
    pub fn admit_new_offer(
        self,
        pinned: WorkMemberSeat,
        offerer: &WorkOrderParty,
    ) -> Result<(), WorkOrderError> {
        let eligible = match self {
            Self::NotDeclared => offerer.is_local(),
            Self::AppliedInThisLoad(applied) => applied == pinned,
            Self::NotApplied => false,
            // Nothing was read: this check decides nothing.
            Self::NotKnown => return Err(WorkOrderRefusal::AuthorityNotKnown.into()),
        };
        if eligible {
            Ok(())
        } else {
            Err(WorkOrderRefusal::AuthorityNotLive.into())
        }
    }
}

/// What the host answered when a commit asked whether one seat of a local
/// mob member has ended.
///
/// An order pinned to a seat is ended for its holder only on a KNOWN
/// answer that the seat is no more. "The host seats no such member now" is
/// not that answer: a mob that is not loaded in this process, or is between
/// a restart and its reload, seats nobody, and the seat still stands. So
/// this answer has no default, like [`WorkOfferApplyFact`]: a host whose
/// record does not say that the seat ended says "cannot tell", a host that
/// could not read its record at this moment says "not known", and a commit
/// that has no answer has [`WorkSeatEndFact::CannotTell`]. The two are not
/// one answer: the first is what the host's record decides and no retry
/// changes, the second only says to ask again. It has no wire form and is
/// stored nowhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkSeatEndFact {
    /// The seat stands: the member sits in it, or will again when its mob
    /// is loaded.
    Stands,
    /// The seat has ended, for good: the member was placed again in a
    /// later seat, was retired, or its mob was created again. A host gives
    /// this answer only from its own record of that end, never from the
    /// absence of a member.
    Ended,
    /// The host cannot tell: it read its record, and the record does not
    /// say that this seat ended (the seat is not one it knows, or it keeps
    /// no record of ends). Nothing is ended on this answer, and the input
    /// is refused [`WorkOrderRefusal::AuthorityNotLive`].
    CannotTell,
    /// The host could not read its record now. For a host that composes
    /// mobs: the mob is not loaded in this process, or a load is in
    /// flight. For the host of one loaded mob: its roster is being changed
    /// at this moment. Nothing was read, so nothing is ended and nothing
    /// is said about the seat: the input is answered
    /// [`WorkOrderRefusal::AuthorityNotKnown`], writes nothing, and the
    /// same input, under the same key, can be made again.
    NotKnown,
}

/// What the host answered when a commit asked which seat a local mob
/// member holds now.
///
/// Three answers, and no default. "No seat" is a fact the host read: it
/// seats no such member now, and an input that stands on that member's
/// seat is refused [`WorkOrderRefusal::AuthorityNotLive`]. "Not known" is
/// the absence of a fact: the host could not read what the answer stands
/// on at this moment. A host never answers "no seat" in its place: the
/// first refuses the input, the second only says to ask again. Like
/// [`WorkSeatEndFact`], it has no wire form and is stored nowhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkMemberSeatFact {
    /// The host seats the member now, in this seat.
    Seated(WorkMemberSeat),
    /// The host read its record, and it seats no such member now: a key
    /// no member holds, a member that is gone, and whatever else the host
    /// says has no seat to act from or to be offered work in.
    NoSeat,
    /// The host could not read what the answer stands on now. Nothing was
    /// read, so nothing is said about the member: the input is answered
    /// [`WorkOrderRefusal::AuthorityNotKnown`], writes nothing, and the
    /// same input, under the same key, can be made again.
    NotKnown,
}

impl WorkMemberSeatFact {
    /// The seat the host answered, `None` for both other answers. Whether
    /// the host read that there is no seat or could not read is this
    /// answer's own to say, and this does not say it.
    #[must_use]
    pub const fn seat(self) -> Option<WorkMemberSeat> {
        match self {
            Self::Seated(seat) => Some(seat),
            Self::NoSeat | Self::NotKnown => None,
        }
    }
}

/// A seat the host read, or its reading that the member has none. There is
/// no conversion from a missing answer to "not known": a host says that
/// by name.
impl From<Option<WorkMemberSeat>> for WorkMemberSeatFact {
    fn from(seat: Option<WorkMemberSeat>) -> Self {
        seat.map_or(Self::NoSeat, Self::Seated)
    }
}

impl WorkOrderDesignation {
    /// The acceptor of a new offer as the commit pins it, or one refusal:
    /// the pin and the member check of a new offer, folded once.
    ///
    /// For a key of the mob-member shape it gives the pinned party where
    /// [`Self::pin`] gives one and
    /// [`WorkOfferApplyFact::admit_new_offer`] admits it for that seat and
    /// that offerer, exactly there and nowhere else. Everything else about
    /// such an acceptor is one value
    /// ([`WorkOrderRefusal::AuthorityNotLive`]): a member with no standing
    /// seat, a name that is no member, an answer of the wrong kind, and
    /// every refusal of the member check. The pin's own refusal for a
    /// missing seat ([`WorkOrderRefusal::AcceptorNotSeated`]) is never
    /// given here, so an offerer does not learn from the refusal whether a
    /// seat stands or whether a declaration names the member. For a local
    /// key that is no mob member's, and for the other side of an exchange,
    /// it is the pin and nothing else: no declaration names such a party,
    /// and the two other inputs are not read.
    ///
    /// One answer is no fact about the acceptor: an apply the host could
    /// not read ([`WorkOfferApplyFact::NotKnown`]). For a key of the
    /// mob-member shape it is answered
    /// [`WorkOrderRefusal::AuthorityNotKnown`] before the seat is looked
    /// at, so it is the same for every seat answer.
    ///
    /// This is a pure function of three values a commit holds. It admits
    /// nothing that the pin followed by the member check does not admit,
    /// and refuses nothing they admit. It proves nothing about the commit
    /// that will ask it: not that both answers were asked of the host (a
    /// caller holds a value for "no answer" on each side and can hand it in
    /// unasked), not the order in which a host is asked, not what a door
    /// answers, not that two refusals take the same time, and not whether
    /// the host tells the truth. It reads no store, keeps nothing between
    /// two calls and has no wire form.
    pub fn pin_new_offer_acceptor(
        &self,
        seat: WorkOrderPinFact,
        apply: WorkOfferApplyFact,
        offerer: &WorkOrderParty,
    ) -> Result<WorkOrderParty, WorkOrderError> {
        let member = match self {
            Self::Local { key } => key.as_mob_agent().is_some(),
            Self::Counterpart { .. } => false,
        };
        if !member {
            return self.pin(seat);
        }
        if apply == WorkOfferApplyFact::NotKnown {
            return Err(WorkOrderRefusal::AuthorityNotKnown.into());
        }
        let Ok(party) = self.pin(seat) else {
            return Err(WorkOrderRefusal::AuthorityNotLive.into());
        };
        let Some(pinned) = party.seat() else {
            return Err(WorkOrderRefusal::AuthorityNotLive.into());
        };
        if apply.admit_new_offer(pinned, offerer).is_err() {
            return Err(WorkOrderRefusal::AuthorityNotLive.into());
        }
        Ok(party)
    }
}

/// One side of an order, as a record holds it.
///
/// A local mob member is pinned to the seat the commit bound it in; a
/// counterpart is pinned to the generation of the host declaration it was
/// admitted under. A request never carries a party: it carries a
/// [`WorkOrderDesignation`].
///
/// A stored party is decoded through the same checks its constructors make,
/// so a record cannot hold what no constructor builds: a mob member with no
/// seat, or a seat on another kind of owner. The decode passes over a key it
/// does not know at the party's own level, so a record a later release wrote
/// still reads here; a designation, which comes from a request, refuses one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    try_from = "WorkOrderPartyRepr"
)]
#[non_exhaustive]
pub enum WorkOrderParty {
    /// An owner in this order's own realm and namespace.
    #[non_exhaustive]
    Local {
        /// The owner key. For a mob member this is the one shape a mob
        /// runtime lowers a member to ([`WorkOwnerKey::mob_agent`]).
        key: WorkOwnerKey,
        /// The seat of a mob member, pinned by the commit; `None` for an
        /// owner that is not a mob member.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seat: Option<WorkMemberSeat>,
    },
    /// The declared other side of a host-declared exchange. It never holds a
    /// claim, a lease or attention in this graph.
    #[non_exhaustive]
    Counterpart {
        /// The host-declared exchange this party belongs to.
        exchange: WorkExchangeId,
        /// The generation of that declaration the party was admitted under:
        /// the host's revision at which the exchange was last declared or
        /// changed. An exchange declared again under the same id is another
        /// generation, and so another party.
        generation: u64,
        /// The other side's party, opaque to Core.
        party_ref: WorkCounterpartPartyRef,
    },
}

/// The stored form of a party before its shape is checked; see
/// [`WorkOrderParty`].
#[derive(Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WorkOrderPartyRepr {
    Local {
        key: WorkOwnerKey,
        #[serde(default)]
        seat: Option<WorkMemberSeat>,
    },
    Counterpart {
        exchange: WorkExchangeId,
        generation: u64,
        party_ref: WorkCounterpartPartyRef,
    },
}

impl TryFrom<WorkOrderPartyRepr> for WorkOrderParty {
    type Error = WorkGraphError;

    fn try_from(repr: WorkOrderPartyRepr) -> Result<Self, Self::Error> {
        match repr {
            WorkOrderPartyRepr::Local {
                key,
                seat: Some(seat),
            } => Self::mob_member(key, seat),
            WorkOrderPartyRepr::Local { key, seat: None } => Self::local(key),
            WorkOrderPartyRepr::Counterpart {
                exchange,
                generation,
                party_ref,
            } => Ok(Self::counterpart(exchange, generation, party_ref)),
        }
    }
}

impl WorkOrderParty {
    /// A local owner that is not a mob member (a principal), by its key.
    ///
    /// A key of the mob-member shape is refused: a mob member is a party
    /// only with its seat ([`Self::mob_member`]), so an unseated member can
    /// be neither built nor decoded.
    pub fn local(key: WorkOwnerKey) -> Result<Self, WorkGraphError> {
        if key.as_mob_agent().is_some() {
            return Err(WorkGraphError::InvalidInput(
                "a mob member is a party only with its seat; an unseated member holds no order"
                    .to_string(),
            ));
        }
        Ok(Self::Local { key, seat: None })
    }

    /// A mob member pinned to its seat. `key` must have the mob-member shape
    /// ([`WorkOwnerKey::mob_agent`]): a seat is never pinned on another kind
    /// of owner.
    pub fn mob_member(key: WorkOwnerKey, seat: WorkMemberSeat) -> Result<Self, WorkGraphError> {
        if key.as_mob_agent().is_none() {
            return Err(WorkGraphError::InvalidInput(
                "a mob member needs a mob-member owner key (kind agent, id mob/<mob_id>/agent/<identity>)"
                    .to_string(),
            ));
        }
        Ok(Self::Local {
            key,
            seat: Some(seat),
        })
    }

    /// The declared counterpart of an exchange, at one generation of its
    /// declaration.
    pub const fn counterpart(
        exchange: WorkExchangeId,
        generation: u64,
        party_ref: WorkCounterpartPartyRef,
    ) -> Self {
        Self::Counterpart {
            exchange,
            generation,
            party_ref,
        }
    }

    /// The local owner key, `None` for a counterpart.
    pub const fn owner_key(&self) -> Option<&WorkOwnerKey> {
        match self {
            Self::Local { key, .. } => Some(key),
            Self::Counterpart { .. } => None,
        }
    }

    /// The pinned seat of a local mob member, if any.
    pub const fn seat(&self) -> Option<WorkMemberSeat> {
        match self {
            Self::Local { seat, .. } => *seat,
            Self::Counterpart { .. } => None,
        }
    }

    /// The generation of its exchange's declaration that a counterpart was
    /// admitted under; `None` for an owner of this graph.
    pub const fn exchange_generation(&self) -> Option<u64> {
        match self {
            Self::Local { .. } => None,
            Self::Counterpart { generation, .. } => Some(*generation),
        }
    }

    /// Whether this party is an owner of this graph.
    pub const fn is_local(&self) -> bool {
        matches!(self, Self::Local { .. })
    }

    /// How a request would name this party: its key or exchange, without
    /// the seat or generation the commit pinned.
    pub fn designation(&self) -> WorkOrderDesignation {
        match self {
            Self::Local { key, .. } => WorkOrderDesignation::Local { key: key.clone() },
            Self::Counterpart {
                exchange,
                party_ref,
                ..
            } => WorkOrderDesignation::Counterpart {
                exchange: exchange.clone(),
                party_ref: party_ref.clone(),
            },
        }
    }

    /// One unambiguous text key for this party:
    /// `local@<mob incarnation>.<member generation>:<kind>:<id>` for a
    /// seated mob member, `local@-:<kind>:<id>` for a local owner with no
    /// seat, `counterpart@<generation>:<exchange>:<party_ref>` for a
    /// counterpart. The segment before the first `:` holds no `:`, an owner
    /// kind and an exchange id hold none either, so distinct parties never
    /// share a key, and no party shares one with a
    /// [`WorkOrderDesignation`]. The input digest hashes the bound actor by
    /// this key and the order machine compares parties by it, so the same
    /// member name in another seat is another party.
    pub fn canonical(&self) -> String {
        match self {
            Self::Local { key, seat: None } => format!("local@-:{}", key.canonical()),
            Self::Local {
                key,
                seat: Some(seat),
            } => format!(
                "local@{}.{}:{}",
                seat.mob_incarnation,
                seat.member_generation,
                key.canonical()
            ),
            Self::Counterpart {
                exchange,
                generation,
                party_ref,
            } => format!("counterpart@{generation}:{exchange}:{party_ref}"),
        }
    }
}

/// How the host established who an actor is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkActorSource {
    /// A mob member, from the member binding and the seat the host set on
    /// its build.
    MobMember,
    /// A principal the host authenticated on one of its own doors.
    HostPrincipal,
    /// The declared other side of an exchange, from the host's declaration
    /// and the carrier that delivered its input.
    Counterpart,
}

impl WorkActorSource {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MobMember => "mob_member",
            Self::HostPrincipal => "host_principal",
            Self::Counterpart => "counterpart",
        }
    }
}

/// The authenticated party making an order input.
///
/// **Host-bound, never agent-supplied.** The host builds a `WorkActor` from a
/// fact it already holds and binds it on the service that a surface uses. It
/// has no `Deserialize`, no `Serialize` and no JSON schema (compile-time
/// assertions below this type keep it so): no tool argument, wire request or
/// stored context can produce one, and a recorded [`WorkActorRecord`] cannot
/// be turned back into one.
///
/// Constructing one in process is host authority, like holding the service
/// itself. Each constructor checks the shape its source implies, so a caller
/// cannot label an arbitrary name as a mob member or a principal.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkActor {
    party: WorkOrderParty,
    source: WorkActorSource,
}

impl WorkActor {
    /// A mob member in one seat: one incarnation of the member inside one
    /// incarnation of its mob.
    ///
    /// `key` must have the mob-member shape ([`WorkOwnerKey::mob_agent`]);
    /// the host lowers it from the member binding it set on the member's
    /// build. `seat` is the seat that build was made for, from the mob
    /// runtime's own facts. A member of the same name in another seat (the
    /// mob created again, or the member reset, respawned or spawned again)
    /// is another actor.
    pub fn mob_member(key: WorkOwnerKey, seat: WorkMemberSeat) -> Result<Self, WorkGraphError> {
        Ok(Self {
            party: WorkOrderParty::mob_member(key, seat)?,
            source: WorkActorSource::MobMember,
        })
    }

    /// A principal the host authenticated. `key` must be of kind
    /// [`WorkOwnerKind::Principal`].
    pub fn host_principal(key: WorkOwnerKey) -> Result<Self, WorkGraphError> {
        if key.kind != WorkOwnerKind::Principal {
            return Err(WorkGraphError::InvalidInput(
                "a host principal actor needs an owner key of kind principal".to_string(),
            ));
        }
        Ok(Self {
            party: WorkOrderParty::local(key)?,
            source: WorkActorSource::HostPrincipal,
        })
    }

    /// The declared counterpart of a host-declared exchange, at the
    /// generation of the declaration the host admitted it under. Host code
    /// builds it for the caller it authenticated; it is never derived from
    /// delivered content.
    pub const fn counterpart(
        exchange: WorkExchangeId,
        generation: u64,
        party_ref: WorkCounterpartPartyRef,
    ) -> Self {
        Self {
            party: WorkOrderParty::counterpart(exchange, generation, party_ref),
            source: WorkActorSource::Counterpart,
        }
    }

    /// The party this actor is, pinned to its seat or to its declaration's
    /// generation.
    pub const fn party(&self) -> &WorkOrderParty {
        &self.party
    }

    /// How the host established it.
    pub const fn source(&self) -> WorkActorSource {
        self.source
    }

    /// The local owner key, `None` for a counterpart.
    pub const fn owner_key(&self) -> Option<&WorkOwnerKey> {
        self.party.owner_key()
    }

    /// The provenance form a decision record keeps. It can be stored and
    /// read; it cannot be turned back into a `WorkActor`.
    pub fn record(&self) -> WorkActorRecord {
        WorkActorRecord {
            party: self.party.clone(),
            source: self.source,
        }
    }
}

/// Compile-time proof that a type does NOT implement a trait: if it did, the
/// call below would have two candidate impls and fail to compile.
macro_rules! assert_not_impl {
    ($ty:ty, $($bound:tt)+) => {
        const _: fn() = || {
            trait AmbiguousIfImpl<A> {
                fn witness() {}
            }
            impl<T: ?Sized> AmbiguousIfImpl<()> for T {}
            #[allow(dead_code)]
            struct Implemented;
            impl<T: ?Sized + $($bound)+> AmbiguousIfImpl<Implemented> for T {}
            let _ = <$ty as AmbiguousIfImpl<_>>::witness;
        };
    };
}

// A `WorkActor` has no wire form of any kind. These hold in every build of
// the crate, not only in its tests.
assert_not_impl!(WorkActor, serde::de::DeserializeOwned);
assert_not_impl!(WorkActor, serde::Serialize);
#[cfg(feature = "schema")]
assert_not_impl!(WorkActor, schemars::JsonSchema);

// Neither has the host's mark of an observer of work orders: no request,
// tool argument or stored context can produce one.
assert_not_impl!(
    crate::order_read::WorkOrderObservation,
    serde::de::DeserializeOwned
);
assert_not_impl!(crate::order_read::WorkOrderObservation, serde::Serialize);
#[cfg(feature = "schema")]
assert_not_impl!(
    crate::order_read::WorkOrderObservation,
    schemars::JsonSchema
);

// The answer a new offer's member check decides by has no default and no
// wire form: a commit that has no answer has `NotApplied`, and nothing
// stored or sent can produce an answer.
assert_not_impl!(WorkOfferApplyFact, Default);
assert_not_impl!(WorkOfferApplyFact, serde::de::DeserializeOwned);
assert_not_impl!(WorkOfferApplyFact, serde::Serialize);

// A host's reading of the seat a half was sent from lives between one
// answer and the hold of the same input, in one process: the number of a
// stored reading comes from a sequence that starts again with the host's
// process. None of the three types that carry the reading has a serialized
// form, so that it cannot be written anywhere.
assert_not_impl!(crate::order_service::WorkSendingSeatRead, serde::Serialize);
assert_not_impl!(crate::order_service::WorkSendingSeat, serde::Serialize);
assert_not_impl!(crate::order_service::WorkExchangeAnswer, serde::Serialize);

// Nor has the answer an order is severed on: a commit that has no answer
// has `CannotTell`, which ends nothing.
assert_not_impl!(WorkSeatEndFact, Default);
assert_not_impl!(WorkSeatEndFact, serde::de::DeserializeOwned);
assert_not_impl!(WorkSeatEndFact, serde::Serialize);

// Nor has the answer about a member's seat: a host that has no answer
// says which of "no seat" and "not known" it means.
assert_not_impl!(WorkMemberSeatFact, Default);
assert_not_impl!(WorkMemberSeatFact, serde::de::DeserializeOwned);
assert_not_impl!(WorkMemberSeatFact, serde::Serialize);

/// What a record keeps of the actor that made a decision.
///
/// Provenance only: it grants nothing, and no constructor turns it back into
/// a [`WorkActor`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkActorRecord {
    /// The party that acted, with its pinned seat.
    pub party: WorkOrderParty,
    /// How the host had established it.
    pub source: WorkActorSource,
}

/// The authority a committed decision stood on, stamped by the host-side
/// commit. No request type carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkAuthorityBasis {
    /// The namespace grant the service was built with, and nothing more. It
    /// is a fact fixed when the service was built, not a check made at the
    /// commit.
    #[non_exhaustive]
    NamespaceGrant {
        /// Realm of the grant.
        realm_id: String,
        /// Namespace of the grant.
        namespace: WorkNamespace,
    },
    /// A host fence held across the commit. `reference` is the host's own
    /// name for what it checked (a seat, a grant lineage, a declaration at a
    /// revision); Core records it and never interprets it.
    #[non_exhaustive]
    HostFence {
        /// The host's opaque reference.
        reference: String,
    },
}

/// What an order is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderKind {
    /// The subject is an existing item the offerer holds; accepting moves the
    /// whole item to the acceptor.
    Transfer,
    /// The subject is an item the offer proposes; accepting creates it and
    /// gives the acceptor its claim.
    Assign,
}

impl WorkOrderKind {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Transfer => "transfer",
            Self::Assign => "assign",
        }
    }
}

/// Lifecycle state of an order.
///
/// The transitions are owned by the order's lifecycle machine; this is the
/// projected vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderState {
    /// Offered; the intended acceptor has not decided.
    Offered,
    /// Accepted; the acceptor holds the subject until closure.
    Accepted,
    /// The intended acceptor declined. Terminal.
    Declined,
    /// The offer was withdrawn before a decision: by its offerer, or,
    /// where its acceptor is on the other side of an exchange, by that
    /// side, honouring the offerer's request to take the offer back.
    /// Terminal.
    Withdrawn,
    /// The offerer replaced it with a newer order before a decision.
    /// Terminal.
    Superseded,
    /// The offer ran out before a decision. Terminal.
    Expired,
    /// Closed by the acceptor, or handed on. Terminal.
    Closed,
    /// The holder's hold on the subject ended without closure. Terminal.
    Lapsed,
    /// The host cut this half of the order: the exchange that carried it
    /// was withdrawn, a party's seat ended, or the exchange's protocol was
    /// closed. No party decided it. Terminal.
    Severed,
}

impl WorkOrderState {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Offered => "offered",
            Self::Accepted => "accepted",
            Self::Declined => "declined",
            Self::Withdrawn => "withdrawn",
            Self::Superseded => "superseded",
            Self::Expired => "expired",
            Self::Closed => "closed",
            Self::Lapsed => "lapsed",
            Self::Severed => "severed",
        }
    }

    /// Offered or accepted: the order still binds its parties.
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Offered | Self::Accepted)
    }

    /// No further input changes the order.
    pub const fn is_terminal(self) -> bool {
        !self.is_live()
    }

    /// The step that ends this state: the decision for an offered order,
    /// the closure for an accepted one, none for a terminal one. An input
    /// that can end either live state, a sever, takes the step its order's
    /// state names here.
    ///
    /// The types know no side of an exchange. That a sever ends an offered
    /// half on either side and an accepted half on the offering side only
    /// is the rule of the commit that writes a sever, not of this function,
    /// which answers for both live states.
    pub const fn ending_step(self) -> Option<WorkOrderStep> {
        match self {
            Self::Offered => Some(WorkOrderStep::Decision),
            Self::Accepted => Some(WorkOrderStep::Closure),
            Self::Declined
            | Self::Withdrawn
            | Self::Superseded
            | Self::Expired
            | Self::Closed
            | Self::Lapsed
            | Self::Severed => None,
        }
    }
}

/// How a read classifies an order against the present, without writing.
///
/// A commit that ends a holder's claim also ends its order. A write made by
/// an older release, which knows no orders, does not; until an input
/// observes what such a write did, a read reports it here, so an order is
/// never listed as pending or held when it no longer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderStanding {
    /// The stored state is the present state.
    Current,
    /// Still stored as offered, but the offer has run out.
    OfferExpiredUnobserved,
    /// Still stored as accepted, but the holder's claim on the subject is
    /// gone.
    HolderLapsedUnobserved,
    /// Still stored as accepted, but the subject item was ended outside the
    /// order.
    ItemEndedUnobserved,
    /// The stored record is one the order's lifecycle cannot classify:
    /// nothing is said of how the order stands now. Such a record is never
    /// read as `current`, and every input on it is answered as a fault of
    /// the store.
    NotClassified,
}

impl WorkOrderStanding {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::OfferExpiredUnobserved => "offer_expired_unobserved",
            Self::HolderLapsedUnobserved => "holder_lapsed_unobserved",
            Self::ItemEndedUnobserved => "item_ended_unobserved",
            Self::NotClassified => "not_classified",
        }
    }
}

/// Whether the other side of an exchange has an offer this graph sent it,
/// as the host answers at the time of a read
/// ([`WorkOrderHostFacts::sending_half_carried`](crate::WorkOrderHostFacts::sending_half_carried)).
///
/// An offer to the other side of an exchange is committed in the offerer's
/// graph first, and the host then writes its receiving half in the other
/// graph. Between the two the order is `offered` here while nobody on the
/// other side can decide it yet. The offerer is told so on its read of the
/// order ([`WorkOrderRead::carried`](crate::WorkOrderRead::carried)), as is
/// an operator the host marked, on its one read of an order by its id.
/// Nobody else is told.
///
/// Three answers, and no cause: why a half is not written yet is the
/// host's and its operator's, and the answer is the same whatever stands
/// on the other side. "Not known" is the absence of an answer, never
/// "carried" in its place. It decides nothing: no input stands on it, it is
/// held across no commit and it is stored nowhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderCarried {
    /// The host saw the receiving half of the offer written on the other
    /// side.
    Carried,
    /// The offer is admitted in this graph and its receiving half is not
    /// written on the other side yet. That is all the host says: it gives
    /// no cause. The offerer does not make the same offer again; it reads
    /// the order again later and, where the value stays, asks the operator
    /// of the host. Where the host offers its operator a read of the
    /// cause, the operator finds it there.
    NotYet,
    /// The host cannot tell now.
    NotKnown,
}

impl WorkOrderCarried {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Carried => "carried",
            Self::NotYet => "not_yet",
            Self::NotKnown => "not_known",
        }
    }
}

/// Why an accepted order lapsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderLapseCause {
    /// The holder's claim on the subject ended: it released the item, its
    /// lease ran out, or the host released it.
    HolderClaimEnded,
    /// The subject item reached a terminal status outside the order.
    ItemEndedOutsideOrder,
    /// The holder's seat ended: the member that held the subject was
    /// reset, respawned or retired. The commit that writes this cause is
    /// not part of this module yet.
    HolderSeatEnded,
}

impl WorkOrderLapseCause {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HolderClaimEnded => "holder_claim_ended",
            Self::ItemEndedOutsideOrder => "item_ended_outside_order",
            Self::HolderSeatEnded => "holder_seat_ended",
        }
    }
}

/// Why the host severed a half of an order.
///
/// A sever is the host's own act on one half. It records no decision of a
/// party: neither side declined, withdrew or closed. This vocabulary is
/// closed: a cause this build does not know was written by a later build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderSeverCause {
    /// The host withdrew the exchange that carried the order between two
    /// mobs.
    ExchangeWithdrawn,
    /// The seat of a party the order was pinned to ended before the order
    /// was decided, or the seat of its holder ended before the order was
    /// closed.
    PartySeatEnded,
    /// The other side answered, verifiably, that it has closed the
    /// exchange for the protocol this half was offered under.
    ExchangeProtocolClosed,
}

impl WorkOrderSeverCause {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExchangeWithdrawn => "exchange_withdrawn",
            Self::PartySeatEnded => "party_seat_ended",
            Self::ExchangeProtocolClosed => "exchange_protocol_closed",
        }
    }
}

/// What a sever is committed for. The cause of a sever follows from this
/// and is never stated by a caller.
///
/// This value has no wire form and is stored nowhere: it names the three
/// ways a sever can come about, so that the commit takes the cause from
/// [`Self::cause`] and from nowhere else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkOrderSeverSource {
    /// The host's withdrawal request ([`SeverWorkOrderRequest`]): this
    /// host's own withdrawal of an exchange, or the other host's, carried
    /// through that exchange. The request names an order and the host's
    /// reference and has no place for a cause.
    WithdrawalRequest,
    /// A verified answer of the other side that it has closed the exchange
    /// for the protocol a half was offered under. That answer is a value
    /// only the cross-mob verification makes; it is not a type of this
    /// module and no request carries it.
    VerifiedClosureAnswer,
    /// A commit observed that the seat of a party the order is pinned to
    /// has ended. No request states this cause: the commit that observes
    /// the ended seat records it, as an observed expiry is recorded. For
    /// an accepted order it is observed by the commit of
    /// [`WorkOrderInput::Sever`], on the host's answer held across it.
    ObservedSeatEnd,
}

impl WorkOrderSeverSource {
    /// The cause a sever committed for this records.
    pub const fn cause(self) -> WorkOrderSeverCause {
        match self {
            Self::WithdrawalRequest => WorkOrderSeverCause::ExchangeWithdrawn,
            Self::VerifiedClosureAnswer => WorkOrderSeverCause::ExchangeProtocolClosed,
            Self::ObservedSeatEnd => WorkOrderSeverCause::PartySeatEnded,
        }
    }
}

/// One of the keyed steps of an order's life: at most three, and one more
/// where the offerer asked to take an offer back from the other side of an
/// exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderStep {
    /// The offer that creates the order.
    Offer,
    /// The one decision that ends the offered state.
    Decision,
    /// The closure of an accepted order.
    Closure,
    /// The offerer's request to take a still-offered order back from the
    /// other side of an exchange. It ends nothing: the order stays offered
    /// until the other side decides, and that decision is the order's
    /// [`Self::Decision`] as ever.
    TakeBack,
}

impl WorkOrderStep {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Offer => "offer",
            Self::Decision => "decision",
            Self::Closure => "closure",
            Self::TakeBack => "take_back",
        }
    }
}

/// Every input an order's lifecycle takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderInputKind {
    /// The offerer offers.
    Offer,
    /// The intended acceptor accepts.
    Accept,
    /// The intended acceptor declines.
    Decline,
    /// A withdrawal before a decision: the offerer's, or the other
    /// side's of an offer its offerer asked to take back. The decision's
    /// actor says who withdrew.
    Withdraw,
    /// The offerer replaces a still-offered order with a newer one.
    Supersede,
    /// The holder closes.
    Close,
    /// A successor order on the same item was accepted while this order's
    /// holder still held it. Never requested by a caller.
    HandOver,
    /// A commit observed that the offer had run out.
    Expire,
    /// A commit ended, or observed the end of, the holder's hold on the
    /// subject.
    Lapse,
    /// This half of the order was cut. Two requests state it. The host's
    /// own, for an exchange it withdraws, is [`SeverWorkOrderRequest`], made
    /// by no party under a derived key. The other is a party's
    /// ([`WorkOrderInput::Sever`]): the offerer, or an operator of the
    /// host, ends an accepted order whose holder's seat has ended, under a
    /// key of its own, and the decision names it.
    Sever,
    /// The offerer asked to take a still-offered order back from the other
    /// side of an exchange. No request states it: it is what a commit
    /// records for the offerer's [`WorkOrderInput::Withdraw`] of an order
    /// the other side decides. The order stays offered.
    TakeBack,
}

impl WorkOrderInputKind {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Offer => "offer",
            Self::Accept => "accept",
            Self::Decline => "decline",
            Self::Withdraw => "withdraw",
            Self::Supersede => "supersede",
            Self::Close => "close",
            Self::HandOver => "hand_over",
            Self::Expire => "expire",
            Self::Lapse => "lapse",
            Self::Sever => "sever",
            Self::TakeBack => "take_back",
        }
    }

    /// The step this input takes, where the input alone decides it.
    ///
    /// `None` for a sever: it ends an offered half at the decision step and
    /// an accepted half at the closure step, so the order's state at the
    /// cut decides ([`WorkOrderState::ending_step`]).
    pub const fn step(self) -> Option<WorkOrderStep> {
        match self {
            Self::Offer => Some(WorkOrderStep::Offer),
            Self::Accept | Self::Decline | Self::Withdraw | Self::Supersede | Self::Expire => {
                Some(WorkOrderStep::Decision)
            }
            Self::Close | Self::HandOver | Self::Lapse => Some(WorkOrderStep::Closure),
            Self::Sever => None,
            Self::TakeBack => Some(WorkOrderStep::TakeBack),
        }
    }

    /// The state the order is in after this input commits.
    pub const fn resulting_state(self) -> WorkOrderState {
        match self {
            Self::Offer => WorkOrderState::Offered,
            Self::Accept => WorkOrderState::Accepted,
            Self::Decline => WorkOrderState::Declined,
            Self::Withdraw => WorkOrderState::Withdrawn,
            Self::Supersede => WorkOrderState::Superseded,
            Self::Close | Self::HandOver => WorkOrderState::Closed,
            Self::Expire => WorkOrderState::Expired,
            Self::Lapse => WorkOrderState::Lapsed,
            Self::Sever => WorkOrderState::Severed,
            // A request to take an offer back ends nothing.
            Self::TakeBack => WorkOrderState::Offered,
        }
    }
}

/// One operation of the order protocol: what a request asks for.
///
/// An operation is an input kind and, for an offer, the kind of order
/// offered. A replacement is an offer that names what it replaces and is no
/// operation of its own. The kinds a commit observes (supersede, hand over,
/// expire, lapse) are no operations: no request states them.
///
/// Each protocol number has a closed set of operations
/// ([`work_order_protocol_operations`]). A build may serve fewer than its
/// protocol's set to its own host's principals and refuses the rest with
/// [`WorkOrderRefusal::OperationNotServed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderOperation {
    /// An offer of a transfer.
    OfferTransfer,
    /// An offer of an assign.
    OfferAssign,
    /// An accept.
    Accept,
    /// A decline.
    Decline,
    /// A withdrawal: by the offerer, or by the other side of an exchange
    /// where the offerer asked it to take the offer back.
    Withdraw,
    /// A close by the holder.
    Close,
    /// A sever: the host's own, or the offerer's or a host operator's end
    /// of an accepted order whose holder is gone.
    Sever,
}

impl WorkOrderOperation {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OfferTransfer => "offer_transfer",
            Self::OfferAssign => "offer_assign",
            Self::Accept => "accept",
            Self::Decline => "decline",
            Self::Withdraw => "withdraw",
            Self::Close => "close",
            Self::Sever => "sever",
        }
    }

    /// The input kind this operation is.
    pub const fn input_kind(self) -> WorkOrderInputKind {
        match self {
            Self::OfferTransfer | Self::OfferAssign => WorkOrderInputKind::Offer,
            Self::Accept => WorkOrderInputKind::Accept,
            Self::Decline => WorkOrderInputKind::Decline,
            Self::Withdraw => WorkOrderInputKind::Withdraw,
            Self::Close => WorkOrderInputKind::Close,
            Self::Sever => WorkOrderInputKind::Sever,
        }
    }

    /// The kind of order offered, for an offer; `None` for every other
    /// operation, whose request does not state the order's kind.
    pub const fn order_kind(self) -> Option<WorkOrderKind> {
        match self {
            Self::OfferTransfer => Some(WorkOrderKind::Transfer),
            Self::OfferAssign => Some(WorkOrderKind::Assign),
            Self::Accept | Self::Decline | Self::Withdraw | Self::Close | Self::Sever => None,
        }
    }
}

/// The operations of protocol 1, in declaration order.
const WORK_ORDER_PROTOCOL_1_OPERATIONS: &[WorkOrderOperation] = &[
    WorkOrderOperation::OfferTransfer,
    WorkOrderOperation::OfferAssign,
    WorkOrderOperation::Accept,
    WorkOrderOperation::Decline,
    WorkOrderOperation::Withdraw,
    WorkOrderOperation::Close,
    WorkOrderOperation::Sever,
];

/// The closed set of operations of one order protocol number; `None` for a
/// number this build does not know.
///
/// The set of a number is fixed with the number. An operation added later
/// is a later protocol number, never an addition to the set of a number
/// that exists: a host on an earlier build would otherwise meet, through an
/// exchange and under a number it speaks, an operation it does not know. A
/// pinned row holds each set, so such a change fails it.
///
/// So an exchange is served under a protocol number only by a build that
/// serves every operation of that number's set, and an input that arrives
/// through an exchange and states an operation outside its protocol's set
/// is refused in the same way by every build.
///
/// The pin binds from the first release that serves an exchange: until
/// then nothing has been served under any number, and the set of protocol
/// 1 may still be changed on purpose. One point is open for the cross-mob
/// piece: whether an answer mirrored through an exchange can state a kind
/// a commit observes (an expiry decided on the accepting half). If it can,
/// the set gains it before any exchange is served.
pub const fn work_order_protocol_operations(
    protocol: u32,
) -> Option<&'static [WorkOrderOperation]> {
    match protocol {
        1 => Some(WORK_ORDER_PROTOCOL_1_OPERATIONS),
        _ => None,
    }
}

/// How an accepted order ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderCloseOutcome {
    /// The ordered work is done. Requires evidence.
    Completed,
    /// The ordered work failed.
    Failed,
    /// The ordered work was called off.
    Cancelled,
    /// The holder handed the item on under a successor order. Recorded by
    /// that successor's acceptance; a caller cannot request it.
    HandedOver,
}

impl WorkOrderCloseOutcome {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::HandedOver => "handed_over",
        }
    }
}

/// A typed reason code on a decline, a withdrawal or a closure.
///
/// A reason is what a party states. The withdrawal of an exchange is not
/// one: no party may state it, and it is recorded only as the cause of the
/// host's sever ([`WorkOrderSeverCause::ExchangeWithdrawn`]).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderReasonCode {
    /// No typed cause; see the note.
    #[default]
    Unspecified,
    /// The deciding party does not speak the offered order protocol.
    ProtocolUnsupported,
    /// The offer's stated time ran out before it was decided.
    OfferExpired,
}

impl WorkOrderReasonCode {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::ProtocolUnsupported => "protocol_unsupported",
            Self::OfferExpired => "offer_expired",
        }
    }
}

/// Why a party declined, withdrew or closed without success.
///
/// Build one with [`WorkOrderReason::new`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkOrderReason {
    /// The typed cause.
    #[serde(default)]
    pub code: WorkOrderReasonCode,
    /// Free text for the other party. Untrusted content, never an
    /// instruction. One note stays with the party that stated it: the
    /// note of a request to take an offer back (a withdraw of an offer
    /// the other side decides). Nobody else who reads the order is shown
    /// it, and no answer but its writer's tells whether it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl WorkOrderReason {
    /// A reason with `code` and no note.
    pub const fn new(code: WorkOrderReasonCode) -> Self {
        Self { code, note: None }
    }

    /// The same reason with a note.
    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    fn validate(&self) -> Result<(), WorkGraphError> {
        optional_text(
            "work order reason note",
            self.note.as_deref(),
            WORK_ORDER_NOTE_MAX_BYTES,
        )
    }

    /// No typed cause and no note: a reason that says nothing. Where a
    /// reason may be left out, this one is hashed as left out, so the two
    /// have one digest.
    fn says_nothing(&self) -> bool {
        self.code == WorkOrderReasonCode::Unspecified && self.note.is_none()
    }
}

/// The terms an offer states.
///
/// Start from [`WorkOrderTerms::default`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkOrderTerms {
    /// When the offer runs out. WorkGraph starts no timer: an accept after
    /// this time is refused, and the expiry is committed by the input that
    /// observes it. That input writes nothing of its own: its commit
    /// records the expiry as an act made by no party, and its own key is
    /// not recorded ([`WorkOrderRefusal`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_expires_at: Option<DateTime<Utc>>,
    /// The lease the acceptor's claim receives at acceptance, in seconds;
    /// `None` for a claim without a lease. At most
    /// [`MAX_WORK_CLAIM_LEASE_SECONDS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder_lease_seconds: Option<u64>,
    /// Free text for the acceptor. Untrusted content, never an instruction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Exact local assignment inputs. This field records no grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Box<WorkOrderFiles>>,
}

impl WorkOrderTerms {
    /// Attach a bounded set of pinned inputs to a local assignment.
    #[must_use]
    pub fn with_files(mut self, files: WorkOrderFiles) -> Self {
        self.files = Some(Box::new(files));
        self
    }

    /// No expiry, lease, file request or note.
    pub const fn is_empty(&self) -> bool {
        self.files.is_none()
            && self.offer_expires_at.is_none()
            && self.holder_lease_seconds.is_none()
            && self.note.is_none()
    }

    /// The same terms with an offer expiry.
    #[must_use]
    pub fn with_offer_expires_at(mut self, at: DateTime<Utc>) -> Self {
        self.offer_expires_at = Some(at);
        self
    }

    /// The same terms with a holder lease.
    #[must_use]
    pub fn with_holder_lease_seconds(mut self, seconds: u64) -> Self {
        self.holder_lease_seconds = Some(seconds);
        self
    }

    /// The same terms with a note.
    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    fn validate(&self) -> Result<(), WorkGraphError> {
        if let Some(seconds) = self.holder_lease_seconds
            && (seconds == 0 || seconds > MAX_WORK_CLAIM_LEASE_SECONDS)
        {
            return Err(WorkGraphError::InvalidInput(format!(
                "work order holder lease must be between 1 and {MAX_WORK_CLAIM_LEASE_SECONDS} seconds"
            )));
        }
        // The digest hashes the expiry in whole milliseconds. A finer expiry
        // is refused, so two offers that differ never share a digest.
        if let Some(expires_at) = self.offer_expires_at
            && expires_at.nanosecond() % 1_000_000 != 0
        {
            return Err(WorkGraphError::InvalidInput(
                "work order offer expiry must be a whole number of milliseconds".to_string(),
            ));
        }
        // A time written with second 60 keeps its own text and reads as the
        // same instant as the second after it: two expiries, one digest. It
        // is refused; the caller names the next second.
        if let Some(expires_at) = self.offer_expires_at
            && expires_at.nanosecond() >= 1_000_000_000
        {
            return Err(WorkGraphError::InvalidInput(
                "work order offer expiry must not be written as a leap second".to_string(),
            ));
        }
        optional_text(
            "work order terms note",
            self.note.as_deref(),
            WORK_ORDER_NOTE_MAX_BYTES,
        )
    }
}

/// The item an assign offer proposes.
///
/// It is content only. No item exists for it until the offer is accepted:
/// an offer that is declined, withdrawn, superseded or runs out leaves
/// nothing behind in the graph.
///
/// Build one with [`ProposedWorkItem::new`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ProposedWorkItem {
    /// Title of the item to create.
    pub title: String,
    /// Description of the item to create.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl ProposedWorkItem {
    /// A proposed item titled `title`, with no description.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            description: None,
        }
    }

    /// The same item with a description.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    fn validate(&self) -> Result<(), WorkGraphError> {
        required_text(
            "a proposed work item title",
            &self.title,
            WORK_ORDER_TITLE_MAX_BYTES,
        )?;
        optional_text(
            "a proposed work item description",
            self.description.as_deref(),
            WORK_ORDER_DESCRIPTION_MAX_BYTES,
        )
    }
}

/// What an order concerns.
///
/// A transfer names an existing item at the revision the offer pins: the
/// acceptor accepts the item as it was at that revision, and if the item has
/// moved the acceptance is refused and the offerer offers again. An assign
/// offer proposes an item; the acceptance creates it, and from then on the
/// order's subject is that item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum WorkOrderSubject {
    /// An item of this graph.
    #[non_exhaustive]
    Item {
        /// The item.
        item_id: WorkItemId,
        /// For an offered transfer, the item revision the offer pins; after
        /// an acceptance, the item's revision as that commit left it.
        item_revision: u64,
    },
    /// An item the acceptance will create.
    Proposed(ProposedWorkItem),
}

impl WorkOrderSubject {
    /// The existing item `item_id` at `item_revision`.
    pub const fn item(item_id: WorkItemId, item_revision: u64) -> Self {
        Self::Item {
            item_id,
            item_revision,
        }
    }

    /// The item, once there is one.
    pub const fn item_id(&self) -> Option<&WorkItemId> {
        match self {
            Self::Item { item_id, .. } => Some(item_id),
            Self::Proposed(_) => None,
        }
    }
}

/// The parent a delegated child order preserves.
///
/// The delegating owner keeps the parent item and the order it holds that
/// item under; neither is changed by anything that happens to the child.
/// `order_id` is provenance: it names the order the parent was held under
/// when the child was delegated, whatever became of that order since.
///
/// Build one with [`WorkOrderParent::new`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkOrderParent {
    /// The parent item. The offerer must hold it.
    pub item_id: WorkItemId,
    /// The accepted order the offerer held the parent item under when it
    /// delegated, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_id: Option<WorkOrderId>,
}

impl WorkOrderParent {
    /// The parent item `item_id`, held under no order.
    pub const fn new(item_id: WorkItemId) -> Self {
        Self {
            item_id,
            order_id: None,
        }
    }

    /// The same parent, held under `order_id`.
    #[must_use]
    pub fn with_order(mut self, order_id: WorkOrderId) -> Self {
        self.order_id = Some(order_id);
        self
    }
}

/// One piece of evidence a closure is bound to.
///
/// Which form a closure may carry follows who closes. A holder of this
/// graph names evidence on the subject item, by id. Only the mirrored
/// closure of a counterpart names evidence by digest, because that evidence
/// is in another graph and its content never crosses. A closure that
/// carries the other form is refused
/// ([`WorkOrderInputRequest::validate_for`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum WorkOrderEvidenceRef {
    /// Evidence already recorded on the subject item, by its id.
    #[non_exhaustive]
    Item {
        /// Id of a [`WorkEvidenceRef`](crate::WorkEvidenceRef) on the
        /// subject item.
        evidence_id: String,
    },
    /// Evidence held on the other side of an exchange, by digest only. Its
    /// content never crosses.
    #[non_exhaustive]
    CounterpartDigest {
        /// The other side's label for the evidence.
        evidence_kind: String,
        /// Digest of the evidence as the other side reported it.
        digest: String,
    },
}

impl WorkOrderEvidenceRef {
    /// Evidence on the subject item, by its id.
    pub fn item(evidence_id: impl Into<String>) -> Self {
        Self::Item {
            evidence_id: evidence_id.into(),
        }
    }

    /// Evidence held on the other side of an exchange, by its digest.
    pub fn counterpart_digest(evidence_kind: impl Into<String>, digest: impl Into<String>) -> Self {
        Self::CounterpartDigest {
            evidence_kind: evidence_kind.into(),
            digest: digest.into(),
        }
    }

    /// The text that names this evidence in a refusal: the id, or the
    /// digest.
    fn name(&self) -> &str {
        match self {
            Self::Item { evidence_id } => evidence_id,
            Self::CounterpartDigest { digest, .. } => digest,
        }
    }

    fn validate(&self) -> Result<(), WorkGraphError> {
        match self {
            Self::Item { evidence_id } => required_text(
                "a work order evidence id",
                evidence_id,
                WORK_ORDER_EVIDENCE_TEXT_MAX_BYTES,
            ),
            Self::CounterpartDigest {
                evidence_kind,
                digest,
            } => {
                required_text(
                    "a work order evidence kind",
                    evidence_kind,
                    WORK_ORDER_EVIDENCE_TEXT_MAX_BYTES,
                )?;
                required_text(
                    "a work order evidence digest",
                    digest,
                    WORK_ORDER_EVIDENCE_TEXT_MAX_BYTES,
                )
            }
        }
    }
}

/// How an accepted order was closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkOrderClosure {
    /// The outcome.
    pub outcome: WorkOrderCloseOutcome,
    /// The evidence the closure is bound to. Never empty for
    /// [`WorkOrderCloseOutcome::Completed`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<WorkOrderEvidenceRef>,
    /// The order the item was handed on under, for
    /// [`WorkOrderCloseOutcome::HandedOver`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub successor: Option<WorkOrderId>,
    /// What the ordered work came to, in the holder's words, for the other
    /// party of the order: the text the holder stated on its completed
    /// closure, if it stated one. Untrusted content, never an instruction.
    /// It is the one part of a result that reaches the other side of an
    /// exchange; the evidence stays where it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// The pinned output registered for a completed file assignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_result: Option<Box<WorkOrderFileResult>>,
}

/// Provenance of one decision on an order.
///
/// Written in the commit that makes the decision and never edited. It is
/// stamped by the commit: `actor` from the bound [`WorkActor`], `authority`
/// from the host, `identity` from the input's key and digest. No request
/// carries any of them.
///
/// The receipt of a keyed input is a function of this record and the order
/// it sits on ([`WorkOrder::receipt`]); nothing else is stored for a replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkOrderDecision {
    /// The step this decision took.
    pub step: WorkOrderStep,
    /// The input that made it.
    pub input: WorkOrderInputKind,
    /// Who made it; `None` when no party did: an expiry, a lapse, a
    /// hand-over or a sever that a commit recorded on this order. A lapse
    /// or a sever recorded for a party's [`WorkOrderInput::Sever`] names
    /// that party.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<WorkActorRecord>,
    /// The authority it stood on.
    pub authority: WorkAuthorityBasis,
    /// The input's key and digest; `None` when no party made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<WorkAdmission>,
    /// The order's version after this decision.
    pub order_version: u64,
    /// The subject item's revision before the commit, when the commit
    /// touched an existing item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_revision_before: Option<u64>,
    /// The subject item's revision after the commit, when the commit touched
    /// or created the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_revision_after: Option<u64>,
    /// The stated reason, for a decline, a withdrawal or an unsuccessful
    /// closure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<WorkOrderReason>,
    /// Why the order lapsed, for [`WorkOrderInputKind::Lapse`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lapse_cause: Option<WorkOrderLapseCause>,
    /// Why the host severed this half, for [`WorkOrderInputKind::Sever`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sever_cause: Option<WorkOrderSeverCause>,
    /// When the commit made it.
    pub at: DateTime<Utc>,
}

/// One work order.
///
/// Every field is written by the service's commit. A caller's request
/// supplies content only (see the request types); identity, version, state,
/// the parties' authentication and seats, and provenance are never
/// taken from a caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkOrder {
    /// Identity, minted at the offer.
    pub id: WorkOrderId,
    /// Realm the order lives in.
    pub realm_id: String,
    /// Namespace the order lives in. An order and its subject item share one
    /// realm and namespace.
    pub namespace: WorkNamespace,
    /// The order contract version it was offered under.
    pub protocol: u32,
    /// The record's version: 1 at the offer, plus one per committed input.
    /// Every later input states the version it expects.
    pub version: u64,
    /// What the order is about.
    pub kind: WorkOrderKind,
    /// Who offered. Authenticated: it is the bound actor of the offer, with
    /// its pinned seat.
    pub offerer: WorkOrderParty,
    /// The intended acceptor the offerer named, pinned by the commit. Naming
    /// grants nothing: acceptance requires the bound actor to be this party.
    pub acceptor: WorkOrderParty,
    /// What the order concerns.
    pub subject: WorkOrderSubject,
    /// For a delegated child: the parent it preserves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<WorkOrderParent>,
    /// The terms of the offer.
    #[serde(default, skip_serializing_if = "WorkOrderTerms::is_empty")]
    pub terms: WorkOrderTerms,
    /// Lifecycle state.
    pub state: WorkOrderState,
    /// How it was closed, once closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closure: Option<WorkOrderClosure>,
    /// The earlier order this one replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<WorkOrderId>,
    /// The later order that replaced this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<WorkOrderId>,
    /// For the receiving half of an exchange: the other side's order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counterpart_order: Option<WorkCounterpartOrderRef>,
    /// Provenance of each decision, in the order made. At most one per
    /// [`WorkOrderStep`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<WorkOrderDecision>,
    /// When the offer committed.
    pub created_at: DateTime<Utc>,
    /// When the last input committed.
    pub updated_at: DateTime<Utc>,
    /// When the order reached a terminal state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_at: Option<DateTime<Utc>>,
}

impl WorkOrder {
    /// The recorded decision of `step`, if that step was taken.
    pub fn decision(&self, step: WorkOrderStep) -> Option<&WorkOrderDecision> {
        self.decisions.iter().find(|decision| decision.step == step)
    }

    /// Whether the offerer asked the other side of an exchange to take
    /// this offer back: the record holds the decision entry of that
    /// step, written by the commit that admitted the request. It stays
    /// true for the rest of the order's life, whatever ended the order,
    /// and is never worked out from the order's version.
    pub fn take_back_requested(&self) -> bool {
        self.decision(WorkOrderStep::TakeBack).is_some()
    }

    /// The party that holds the subject under this order: the acceptor while
    /// the order is accepted, otherwise none.
    pub fn holder(&self) -> Option<&WorkOrderParty> {
        (self.state == WorkOrderState::Accepted).then_some(&self.acceptor)
    }

    /// Offered or accepted.
    pub const fn is_live(&self) -> bool {
        self.state.is_live()
    }

    /// The receipt of the keyed input that took `step`, rebuilt from the
    /// order's own decision record.
    ///
    /// A replay of that input's key with the same content is answered with
    /// exactly this value, whatever the order's state has become since: the
    /// decision record is never edited, so the receipt needs no stored copy.
    /// The receipt of a fresh commit is made by this same function, so the
    /// two cannot differ.
    ///
    /// `None` when the step was not taken, when no party took it, and for
    /// the decision of an order that was replaced: a replacement is one
    /// keyed input on two orders, the new order owns the key, and its offer's
    /// receipt (which names the replaced order) is that input's only
    /// receipt. A conflict on that key likewise names the new order and its
    /// offer step.
    pub fn receipt(&self, step: WorkOrderStep) -> Option<WorkOrderReceipt> {
        let decision = self.decision(step)?;
        // A replacement is one keyed input on two orders. The new order owns
        // the key, and its offer's receipt is that input's one receipt; the
        // replaced order records the same key and has no receipt for it.
        if decision.input == WorkOrderInputKind::Supersede {
            return None;
        }
        let identity = decision.identity.clone()?;
        let item = match (self.subject.item_id(), decision.item_revision_after) {
            (Some(item_id), Some(revision_after)) => Some(WorkOrderItemChange {
                item_id: item_id.clone(),
                revision_before: decision.item_revision_before,
                revision_after,
            }),
            _ => None,
        };
        let supersedes = match step {
            WorkOrderStep::Offer => self.supersedes.clone(),
            _ => None,
        };
        Some(WorkOrderReceipt {
            order_id: self.id.clone(),
            step,
            input: decision.input,
            identity,
            order_version: decision.order_version,
            state: decision.input.resulting_state(),
            item,
            supersedes,
            at: decision.at,
        })
    }
}

/// The record of one whole-item transfer.
///
/// Carried by the `accepted` event of a transfer order. It is the durable
/// account of who held the item before and after, at which revisions, and on
/// what authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkOrderTransfer {
    /// The item that changed hands.
    pub item_id: WorkItemId,
    /// The owner before.
    pub from_owner: WorkOwnerKey,
    /// The owner after: the authenticated acceptor.
    pub to_owner: WorkOwnerKey,
    /// The item's revision before the transfer.
    pub item_revision_before: u64,
    /// The item's revision after the transfer.
    pub item_revision_after: u64,
    /// The order's version before the acceptance.
    pub order_version_before: u64,
    /// The order's version after the acceptance.
    pub order_version_after: u64,
    /// The authority the transfer stood on.
    pub authority: WorkAuthorityBasis,
}

/// What happened, on the order ledger.
///
/// On the wire this vocabulary is declared tolerant from its first release:
/// an SDK reader shows the kinds it knows and skips the rest, so a later
/// kind is not a break for a client. THIS type is closed on purpose: a
/// ledger entry whose kind this build does not know was written by a later
/// build, and reading the ledger must fail on it, never drop it, because a
/// projection rebuilt from a ledger with an entry left out would be wrong
/// without saying so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderEventKind {
    /// An offer committed.
    Offered,
    /// An acceptance committed.
    Accepted,
    /// A decline committed.
    Declined,
    /// A withdrawal committed.
    Withdrawn,
    /// The order was replaced by a newer one.
    Superseded,
    /// The offer's expiry was committed.
    Expired,
    /// The order was closed or handed on.
    Closed,
    /// The holder's lapse was committed.
    Lapsed,
    /// The host's sever of this half was committed.
    Severed,
    /// The offerer's request to take the order back from the other side of
    /// an exchange was committed; the order stays offered.
    TakeBackRequested,
}

impl WorkOrderEventKind {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Offered => "offered",
            Self::Accepted => "accepted",
            Self::Declined => "declined",
            Self::Withdrawn => "withdrawn",
            Self::Superseded => "superseded",
            Self::Expired => "expired",
            Self::Closed => "closed",
            Self::Lapsed => "lapsed",
            Self::Severed => "severed",
            Self::TakeBackRequested => "take_back_requested",
        }
    }
}

/// One entry of the order ledger.
///
/// Each entry carries the whole order as the commit left it, so the order
/// projection can be rebuilt from the ledger alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkOrderEvent {
    /// Position in the ledger; assigned by the store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<i64>,
    /// Realm of the order.
    pub realm_id: String,
    /// Namespace of the order.
    pub namespace: WorkNamespace,
    /// What happened.
    pub kind: WorkOrderEventKind,
    /// When the commit made it.
    pub at: DateTime<Utc>,
    /// The order as the commit left it.
    pub order: WorkOrder,
    /// The transfer record, on the `accepted` event of a transfer order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer: Option<WorkOrderTransfer>,
}

/// What a committed input did to the subject item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkOrderItemChange {
    /// The item.
    pub item_id: WorkItemId,
    /// Its revision before the commit; `None` when the commit created it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_before: Option<u64>,
    /// Its revision after the commit.
    pub revision_after: u64,
}

/// The receipt of one committed keyed input.
///
/// A replay of the same key and content returns this receipt unchanged,
/// whatever the order's state has become since: it is evidence of what that
/// input did, not a view of the present. It is rebuilt from the order's
/// decision record ([`WorkOrder::receipt`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkOrderReceipt {
    /// The order the input acted on (for an offer, the order it created).
    pub order_id: WorkOrderId,
    /// The step the input took.
    pub step: WorkOrderStep,
    /// The input.
    pub input: WorkOrderInputKind,
    /// The input's key and digest.
    pub identity: WorkAdmission,
    /// The order's version after the commit.
    pub order_version: u64,
    /// The order's state after the commit.
    pub state: WorkOrderState,
    /// What the commit did to the subject item, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<WorkOrderItemChange>,
    /// For an offer that replaced an earlier order: that order. One key then
    /// names two orders; the new order owns the key, and its receipt names
    /// the one it replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<WorkOrderId>,
    /// When the commit happened.
    pub at: DateTime<Utc>,
}

/// Result of a keyed order input that was not refused.
///
/// The replay verdict has three cases today and a caller should handle
/// each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "outcome", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderOutcome {
    /// The key was new and the input committed.
    #[non_exhaustive]
    Committed {
        /// The receipt of the commit.
        receipt: WorkOrderReceipt,
    },
    /// The key was already recorded with identical content. Nothing was
    /// written; this is the first receipt.
    #[non_exhaustive]
    Replayed {
        /// The receipt of the original commit.
        receipt: WorkOrderReceipt,
    },
    /// The key was already recorded with other content. Nothing was written.
    #[non_exhaustive]
    Conflict {
        /// The key both inputs used.
        input_key: WorkAdmissionKey,
        /// The order that owns the key.
        order_id: WorkOrderId,
        /// The step that owns the key.
        step: WorkOrderStep,
    },
}

impl WorkOrderOutcome {
    /// The receipt for `Committed` and `Replayed`; `None` for a conflict.
    pub const fn receipt(&self) -> Option<&WorkOrderReceipt> {
        match self {
            Self::Committed { receipt } | Self::Replayed { receipt } => Some(receipt),
            Self::Conflict { .. } => None,
        }
    }
}

/// Every refusal code, in declaration order. SDKs and skill text pin
/// against it once the surface is released.
pub const WORK_ORDER_REFUSAL_CODES: &[&str] = &[
    "actor_required",
    "not_intended_acceptor",
    "not_offerer",
    "not_holder",
    "stale_order_version",
    "order_state_mismatch",
    "offer_expired",
    "item_revision_moved",
    "old_owner_mismatch",
    "old_owner_lease_expired",
    "item_not_transferable",
    "acceptor_not_seated",
    "parent_not_held",
    "order_pending",
    "order_held",
    "order_close_required",
    "evidence_required",
    "evidence_unknown",
    "attention_target_occupied",
    "authority_not_live",
    "authority_fence_unsupported",
    "protocol_unsupported",
    "custody_stays_local",
    "counterpart_decides",
    "order_not_found",
    "operation_not_served",
    "authority_not_installed",
    "authority_not_known",
];

/// A typed refusal of an order input, or of an item write on an item held
/// under an accepted order. A refused input writes nothing of its own: no
/// order, no decision of the caller's and, for an input made by a principal
/// of this host, no key.
///
/// Where what refuses an input is a fact the commit observed about the
/// order (an offer that has run out), that same commit records the
/// observation as an act made by no party, with no actor and no identity,
/// and the caller's answer is the refusal. Only an input that has passed
/// every check that comes before the order's state can cause that commit:
/// a caller that is no party to the order makes no commit happen and learns
/// nothing of it. The refused key is not recorded, so the same key again is
/// answered from the order's state as it then is.
///
/// A replayed key with other content is not a refusal: it is
/// [`WorkOrderOutcome::Conflict`].
///
/// On the wire the code set ([`WORK_ORDER_REFUSAL_CODES`]) is meant to be
/// closed at its first release: released SDKs reject a code they do not
/// know, so a code added after that is a breaking change.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "code", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderRefusal {
    /// The service is not bound to a [`WorkActor`]. Only the host can bind
    /// one.
    #[error("this operation needs a host-bound actor")]
    ActorRequired,
    /// The bound actor is not the order's intended acceptor. A member of the
    /// same name in another seat is not: neither after its mob was created
    /// again, nor after the member itself was reset, respawned or spawned
    /// again.
    #[error("the bound actor is not the intended acceptor of this order")]
    NotIntendedAcceptor,
    /// The bound actor is not the order's offerer.
    #[error("the bound actor is not the offerer of this order")]
    NotOfferer,
    /// The item is held under an accepted order by another party. This is
    /// what a former owner gets when it writes the item at its current
    /// revision.
    #[error("work order {order_id} gives this item to another holder")]
    #[non_exhaustive]
    NotHolder {
        /// The accepted order the item is held under.
        order_id: WorkOrderId,
        /// The party that holds it.
        holder: WorkOrderParty,
    },
    /// The input expected another version of the order.
    #[error("stale work order version for {order_id}: expected {expected}, current {current}")]
    #[non_exhaustive]
    StaleOrderVersion {
        /// The order.
        order_id: WorkOrderId,
        /// The version the input expected.
        expected: u64,
        /// The order's version now.
        current: u64,
    },
    /// The order is not in a state that takes this input. When the order is
    /// accepted the refusal names its holder, so a caller that repeats an
    /// acceptance under a new key can see that the order is already its
    /// own.
    #[error("work order {order_id} is {state:?} at version {version} and does not take this input")]
    #[non_exhaustive]
    OrderStateMismatch {
        /// The order.
        order_id: WorkOrderId,
        /// Its state now.
        state: WorkOrderState,
        /// Its version now.
        version: u64,
        /// Its holder now, while it is accepted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        holder: Option<WorkOrderParty>,
    },
    /// The offer ran out before the decision.
    #[error("the offer of work order {order_id} expired at {expired_at}")]
    #[non_exhaustive]
    OfferExpired {
        /// The order.
        order_id: WorkOrderId,
        /// When the offer ran out.
        expired_at: DateTime<Utc>,
    },
    /// The item moved after the offer pinned its revision.
    #[error("work item {item_id} moved from the offered revision {pinned} to {current}")]
    #[non_exhaustive]
    ItemRevisionMoved {
        /// The item.
        item_id: WorkItemId,
        /// The revision the offer pinned.
        pinned: u64,
        /// The item's revision now.
        current: u64,
    },
    /// The offerer does not hold the item's claim.
    #[error("the offerer does not hold the claim of work item {item_id}")]
    #[non_exhaustive]
    OldOwnerMismatch {
        /// The item.
        item_id: WorkItemId,
    },
    /// The offerer's claim on the item has a lease that already ran out.
    #[error("the offerer's lease on work item {item_id} has expired")]
    #[non_exhaustive]
    OldOwnerLeaseExpired {
        /// The item.
        item_id: WorkItemId,
    },
    /// The item is not in a status that can change hands.
    #[error("work item {item_id} is {status:?} and cannot be transferred")]
    #[non_exhaustive]
    ItemNotTransferable {
        /// The item.
        item_id: WorkItemId,
        /// Its status now.
        status: WorkStatus,
    },
    /// An offer designates a mob member that has no seat now, so the commit
    /// has nothing to pin the offer to. An offer is made to one incarnation
    /// of a member, never to a name.
    #[error("the designated acceptor has no seat now")]
    AcceptorNotSeated,
    /// A delegated child was offered or accepted, and its offerer does not
    /// hold the parent item.
    #[error("the offerer does not hold the parent work item {item_id}")]
    #[non_exhaustive]
    ParentNotHeld {
        /// The parent item.
        item_id: WorkItemId,
    },
    /// The item already has an order in the slot this input needs.
    #[error("work item {item_id} already has work order {order_id} pending")]
    #[non_exhaustive]
    OrderPending {
        /// The item.
        item_id: WorkItemId,
        /// The order that occupies the slot.
        order_id: WorkOrderId,
    },
    /// The item is held under an accepted order whose holder's lease has not
    /// run out, so it cannot be claimed.
    #[error("work item {item_id} is held under work order {order_id}")]
    #[non_exhaustive]
    OrderHeld {
        /// The item.
        item_id: WorkItemId,
        /// The accepted order.
        order_id: WorkOrderId,
    },
    /// The item is held under an accepted order and must be closed through
    /// that order, with evidence.
    #[error("work item {item_id} must be closed through work order {order_id}")]
    #[non_exhaustive]
    OrderCloseRequired {
        /// The item.
        item_id: WorkItemId,
        /// The accepted order.
        order_id: WorkOrderId,
    },
    /// A completed closure named no evidence.
    #[error("closing a work order as completed needs evidence")]
    EvidenceRequired,
    /// A closure named evidence the subject item does not hold, or evidence
    /// that was withdrawn.
    #[error("evidence {evidence_id} is not current evidence of the subject item")]
    #[non_exhaustive]
    EvidenceUnknown {
        /// The evidence id that did not resolve.
        evidence_id: String,
    },
    /// The acceptor already has attention that excludes the item's.
    #[error("the acceptor's attention target is occupied")]
    AttentionTargetOccupied,
    /// The host's authority for this act is not current. Nothing was written
    /// and nothing is disclosed.
    #[error("the authority for this order input is not current")]
    AuthorityNotLive,
    /// The host installed an authority fence and the store cannot hold it
    /// across the commit.
    #[error("the store cannot hold the host's authority fence across this commit")]
    AuthorityFenceUnsupported,
    /// The offered order protocol is not one this release speaks.
    #[error("order protocol {offered} is not supported (this release speaks {supported})")]
    #[non_exhaustive]
    ProtocolUnsupported {
        /// The protocol the input named.
        offered: u32,
        /// The protocol this release speaks.
        supported: u32,
    },
    /// A whole-item transfer names a counterpart of another mob. Custody
    /// never crosses an exchange.
    #[error("a whole item cannot be transferred to a counterpart of another mob")]
    CustodyStaysLocal,
    /// The order's acceptor is the counterpart of an exchange, so the other
    /// side decides it. The offerer cannot end, replace or expire it on
    /// its own side. It asks: its first withdraw of a still-offered order
    /// is recorded as a request to take the offer back, which ends
    /// nothing. This is the answer to a second such withdraw and to its
    /// sever of an order the other side holds; the order ends only when
    /// the other side's answer is admitted.
    #[error("work order {order_id} is decided on the other side of its exchange")]
    #[non_exhaustive]
    CounterpartDecides {
        /// The order.
        order_id: WorkOrderId,
    },
    /// No such order for this caller. An order the caller is not a party to
    /// answers exactly like one that does not exist.
    #[error("work order {order_id} not found")]
    #[non_exhaustive]
    OrderNotFound {
        /// The order id the input named.
        order_id: WorkOrderId,
    },
    /// This build's order service does not serve the operation the input
    /// states. It is refused before anything is read or written, so the
    /// answer names the operation and nothing of an order.
    ///
    /// It answers an input made by a principal of this host, and never one
    /// that arrives through an exchange: the set of operations of a
    /// protocol number is fixed ([`work_order_protocol_operations`]), and a
    /// build that does not serve all of it does not serve that exchange.
    /// No key is recorded, so the same key is a fresh key on a build that
    /// serves the operation. After a step back to a build that does not
    /// serve an operation, this is the answer also for a key a later build
    /// recorded: it says that this build does not serve the operation, and
    /// is not to be read as "this input was never made". First returned by
    /// the order service's first form, which serves offers of a transfer,
    /// declines and withdrawals only.
    #[error("this build does not serve the work order operation {}", .operation.as_str())]
    #[non_exhaustive]
    OperationNotServed {
        /// The operation the input stated.
        operation: WorkOrderOperation,
    },
    /// The realm is governed and no order authority is installed, so no
    /// order input can be checked against the host's authority. The name
    /// is a working name: it is settled when the piece that installs the
    /// authority, and first returns this, is written.
    #[error("this realm is governed and no work order authority is installed")]
    AuthorityNotInstalled,
    /// The host could not read, now, what this input stands on (a store
    /// it has not loaded and cannot read, a load in flight), or said that
    /// it could not hold its answer across the write. It is not "the
    /// authority is not live": the host read no fact against the input,
    /// so nothing is said about the parties. Nothing was written and no
    /// key was recorded: the same input, under the same key, can be made
    /// again.
    #[error(
        "the host could not read, or could not hold across the write, what this input stands on; nothing was written, make it again"
    )]
    AuthorityNotKnown,
}

impl WorkOrderRefusal {
    /// The stable wire code, one of [`WORK_ORDER_REFUSAL_CODES`].
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ActorRequired => "actor_required",
            Self::NotIntendedAcceptor => "not_intended_acceptor",
            Self::NotOfferer => "not_offerer",
            Self::NotHolder { .. } => "not_holder",
            Self::StaleOrderVersion { .. } => "stale_order_version",
            Self::OrderStateMismatch { .. } => "order_state_mismatch",
            Self::OfferExpired { .. } => "offer_expired",
            Self::ItemRevisionMoved { .. } => "item_revision_moved",
            Self::OldOwnerMismatch { .. } => "old_owner_mismatch",
            Self::OldOwnerLeaseExpired { .. } => "old_owner_lease_expired",
            Self::ItemNotTransferable { .. } => "item_not_transferable",
            Self::AcceptorNotSeated => "acceptor_not_seated",
            Self::ParentNotHeld { .. } => "parent_not_held",
            Self::OrderPending { .. } => "order_pending",
            Self::OrderHeld { .. } => "order_held",
            Self::OrderCloseRequired { .. } => "order_close_required",
            Self::EvidenceRequired => "evidence_required",
            Self::EvidenceUnknown { .. } => "evidence_unknown",
            Self::AttentionTargetOccupied => "attention_target_occupied",
            Self::AuthorityNotLive => "authority_not_live",
            Self::AuthorityFenceUnsupported => "authority_fence_unsupported",
            Self::ProtocolUnsupported { .. } => "protocol_unsupported",
            Self::CustodyStaysLocal => "custody_stays_local",
            Self::CounterpartDecides { .. } => "counterpart_decides",
            Self::OrderNotFound { .. } => "order_not_found",
            Self::OperationNotServed { .. } => "operation_not_served",
            Self::AuthorityNotInstalled => "authority_not_installed",
            Self::AuthorityNotKnown => "authority_not_known",
        }
    }
}

/// Why an order operation did not complete.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorkOrderError {
    /// The requested input did not commit. The service can still record an
    /// observed expiry or lapse without recording a decision or key for the caller.
    #[error(transparent)]
    Refused(#[from] WorkOrderRefusal),
    /// A WorkGraph error: malformed input, a store failure, a stale item
    /// revision.
    #[error(transparent)]
    Graph(#[from] WorkGraphError),
    /// A stored input digest names a form this build cannot compute. It was
    /// written by a release that hashes differently. The request under that
    /// key is neither a replay nor a conflict here, and nothing is written.
    #[error(
        "the stored work order input digest has the form `{form}`, which this build cannot compute"
    )]
    #[non_exhaustive]
    DigestFormUnknown {
        /// The form the stored digest names.
        form: String,
    },
    /// A stored input digest has no form, is not of the three parts
    /// `<form>:<hash name>:<digits>`, or names a form this build writes and
    /// is not `<form>:sha256:<64 lowercase hexadecimal digits>`. The record
    /// is not one this module wrote.
    #[error("the stored work order input digest is not of a known shape")]
    DigestMalformed,
}

/// The resolved realm and namespace an order input acts in.
///
/// The service resolves it from the request's optional scope fields and its
/// own namespace grant; the digest hashes this resolved form, so a request
/// that names its scope and one that leaves it to the default digest alike.
///
/// Build one with [`WorkOrderScope::new`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkOrderScope {
    /// The realm.
    pub realm_id: String,
    /// The namespace.
    pub namespace: WorkNamespace,
}

impl WorkOrderScope {
    /// A scope of `realm_id` and `namespace`.
    pub fn new(realm_id: impl Into<String>, namespace: WorkNamespace) -> Self {
        Self {
            realm_id: realm_id.into(),
            namespace,
        }
    }
}

const fn current_protocol() -> u32 {
    WORK_ORDER_PROTOCOL
}

/// A request to offer a work order.
///
/// **Content only.** The offerer is the bound [`WorkActor`], never a field
/// of this request. The order's id, version and state are assigned by the
/// commit. `acceptor` designates the intended acceptor and grants nothing;
/// the commit pins its seat, or its declaration's generation.
///
/// Build one with [`OfferWorkOrderRequest::transfer`] or
/// [`OfferWorkOrderRequest::assign`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct OfferWorkOrderRequest {
    /// Realm, when the caller states it; otherwise the service's own. Never
    /// widens the namespace grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    /// Namespace, when the caller states it; otherwise the service's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    /// What the order is about.
    pub kind: WorkOrderKind,
    /// The intended acceptor, as a designation.
    pub acceptor: WorkOrderDesignation,
    /// The subject: an existing item for a transfer, a proposed item for an
    /// assign.
    pub subject: WorkOrderSubject,
    /// For a delegated child (an assign offer): the parent item the offerer
    /// holds, and the order it holds it under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<WorkOrderParent>,
    /// The terms.
    #[serde(default, skip_serializing_if = "WorkOrderTerms::is_empty")]
    pub terms: WorkOrderTerms,
    /// A still-offered order of the same offerer that this offer replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<WorkOrderId>,
    /// The order contract version offered. Defaults to
    /// [`WORK_ORDER_PROTOCOL`].
    #[serde(default = "current_protocol")]
    pub protocol: u32,
    /// For the receiving half of an exchange: the other side's order. Set by
    /// host code that admits a counterpart's offer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counterpart_order: Option<WorkCounterpartOrderRef>,
}

impl OfferWorkOrderRequest {
    fn new(kind: WorkOrderKind, acceptor: WorkOrderDesignation, subject: WorkOrderSubject) -> Self {
        Self {
            realm_id: None,
            namespace: None,
            kind,
            acceptor,
            subject,
            parent: None,
            terms: WorkOrderTerms::default(),
            supersedes: None,
            protocol: WORK_ORDER_PROTOCOL,
            counterpart_order: None,
        }
    }

    /// Offer the whole of `item_id`, as it is at `item_revision`, to
    /// `acceptor`.
    pub fn transfer(
        acceptor: WorkOrderDesignation,
        item_id: WorkItemId,
        item_revision: u64,
    ) -> Self {
        Self::new(
            WorkOrderKind::Transfer,
            acceptor,
            WorkOrderSubject::item(item_id, item_revision),
        )
    }

    /// Offer the proposed `item` to `acceptor`. Nothing is created until the
    /// offer is accepted.
    pub fn assign(acceptor: WorkOrderDesignation, item: ProposedWorkItem) -> Self {
        Self::new(
            WorkOrderKind::Assign,
            acceptor,
            WorkOrderSubject::Proposed(item),
        )
    }

    /// The same request with an explicit scope.
    #[must_use]
    pub fn with_scope(mut self, realm_id: impl Into<String>, namespace: WorkNamespace) -> Self {
        self.realm_id = Some(realm_id.into());
        self.namespace = Some(namespace);
        self
    }

    /// The same request with `terms`.
    #[must_use]
    pub fn with_terms(mut self, terms: WorkOrderTerms) -> Self {
        self.terms = terms;
        self
    }

    /// The same request as a delegated child of `parent`.
    #[must_use]
    pub fn with_parent(mut self, parent: WorkOrderParent) -> Self {
        self.parent = Some(parent);
        self
    }

    /// The same request, replacing the still-offered order `supersedes`.
    #[must_use]
    pub fn with_supersedes(mut self, supersedes: WorkOrderId) -> Self {
        self.supersedes = Some(supersedes);
        self
    }

    /// The same request as the receiving half of the other side's
    /// `counterpart_order`.
    #[must_use]
    pub fn with_counterpart_order(mut self, counterpart_order: WorkCounterpartOrderRef) -> Self {
        self.counterpart_order = Some(counterpart_order);
        self
    }

    /// The operation this request asks for: an offer of its kind of order.
    pub const fn operation(&self) -> WorkOrderOperation {
        match self.kind {
            WorkOrderKind::Transfer => WorkOrderOperation::OfferTransfer,
            WorkOrderKind::Assign => WorkOrderOperation::OfferAssign,
        }
    }

    /// Check the request's own shape, before any store is read.
    ///
    /// Refused: a protocol this release does not speak
    /// ([`WorkOrderRefusal::ProtocolUnsupported`]); a transfer to a
    /// counterpart ([`WorkOrderRefusal::CustodyStaysLocal`]). Invalid: a
    /// transfer without an existing item, an assign without a proposed item,
    /// a parent on a transfer, a blank or oversized title, an empty or
    /// oversized description or note, a lease outside its bounds, an expiry
    /// finer than a millisecond.
    pub fn validate(&self) -> Result<(), WorkOrderError> {
        if self.protocol != WORK_ORDER_PROTOCOL {
            return Err(WorkOrderRefusal::ProtocolUnsupported {
                offered: self.protocol,
                supported: WORK_ORDER_PROTOCOL,
            }
            .into());
        }
        match (self.kind, &self.subject) {
            (WorkOrderKind::Transfer, WorkOrderSubject::Item { .. }) => {
                if !self.acceptor.is_local() {
                    return Err(WorkOrderRefusal::CustodyStaysLocal.into());
                }
                if self.parent.is_some() {
                    return Err(WorkGraphError::InvalidInput(
                        "a transfer offer has no parent; only an assign offer delegates a child"
                            .to_string(),
                    )
                    .into());
                }
            }
            (WorkOrderKind::Assign, WorkOrderSubject::Proposed(item)) => item.validate()?,
            (WorkOrderKind::Transfer, WorkOrderSubject::Proposed(_)) => {
                return Err(WorkGraphError::InvalidInput(
                    "a transfer offer names an existing item, not a proposed one".to_string(),
                )
                .into());
            }
            (WorkOrderKind::Assign, WorkOrderSubject::Item { .. }) => {
                return Err(WorkGraphError::InvalidInput(
                    "an assign offer proposes an item, it does not name an existing one"
                        .to_string(),
                )
                .into());
            }
        }
        self.terms.validate()?;
        if let Some(files) = &self.terms.files {
            if self.kind != WorkOrderKind::Assign
                || !self.acceptor.is_local()
                || self.counterpart_order.is_some()
            {
                return Err(WorkGraphError::InvalidInput(
                    "file handoffs require a local assignment".into(),
                )
                .into());
            }
            files.validate()?;
        }
        Ok(())
    }

    /// The canonical digest of this offer by `actor` in `scope`.
    ///
    /// # What is hashed
    ///
    /// SHA-256 over these bytes, in this order:
    ///
    /// 1. [`WORK_ORDER_INPUT_DIGEST_DOMAIN`] as UTF-8;
    /// 2. one zero byte;
    /// 3. the canonical JSON of the body below.
    ///
    /// Canonical JSON here means: UTF-8; object keys in ascending byte
    /// order; no whitespace; arrays in the given order; integers in decimal;
    /// a field that is absent is omitted, never written as `null`. Because
    /// absent fields are omitted, a field added in a later release leaves
    /// the digest of every request that does not use it unchanged. The
    /// object and array encoding is written out by hand in this module; it
    /// does not follow the derived serde form of any type.
    ///
    /// Strings are escaped as JSON requires and no further: `"` and `\`
    /// with a backslash; backspace, form feed, line feed, carriage return
    /// and tab as `\b`, `\f`, `\n`, `\r`, `\t`; every other character below
    /// U+0020 as `\u00XX` with lowercase hexadecimal digits; everything
    /// else, U+007F, U+2028, U+2029 and characters outside the basic plane
    /// included, as its own UTF-8 bytes. A fixed digest over a text that
    /// holds each of those pins it, so a change of the JSON library cannot
    /// move a digest unseen.
    ///
    /// Two requests of one meaning have one digest: an empty note or
    /// description is refused rather than read as absent, an expiry finer
    /// than a millisecond is refused, and a reason that may be left out and
    /// says nothing is hashed as left out.
    ///
    /// The body of an offer:
    ///
    /// ```text
    /// { "actor": <canonical key of the bound actor's party>,
    ///   "content": {
    ///     "acceptor": <canonical key of the designated acceptor>,
    ///     "counterpart_order": <text, if set>,
    ///     "kind": "transfer" | "assign",
    ///     "parent": { "item_id": <text>, "order_id": <text, if set> }, if set
    ///     "protocol": <integer>,
    ///     "subject": { "item": { "item_id": <text>, "item_revision": <integer> } }
    ///              | { "proposed": { "description": <text, if set>,
    ///                                "title": <text> } },
    ///     "supersedes": <text, if set>,
    ///     "terms": { "holder_lease_seconds": <integer, if set>,
    ///                "note": <text, if set>,
    ///                "offer_expires_at_ms": <integer UTC milliseconds, if set> } },
    ///   "input": "offer",
    ///   "namespace": <text>,
    ///   "realm_id": <text> }
    /// ```
    ///
    /// The actor's canonical key holds its pinned seat
    /// ([`WorkOrderParty::canonical`]), so the same request by a member of
    /// the same name in another seat has another digest.
    /// The request's own optional `realm_id` and `namespace` are NOT hashed;
    /// the resolved `scope` is. The result is the digest's form
    /// ([`WORK_ORDER_INPUT_DIGEST_FORM`]), `:sha256:`, and the lowercase
    /// hexadecimal digest, so a stored digest says which form made it.
    ///
    /// Only a request that passes [`Self::validate_for`] has a digest: the
    /// check runs first, here, so nothing can hash a request that would be
    /// refused for its shape, and no caller has to remember the order of
    /// two calls.
    pub fn input_digest(
        &self,
        scope: &WorkOrderScope,
        actor: &WorkActor,
    ) -> Result<String, WorkOrderError> {
        self.validate_for(actor)?;
        Ok(digest_in(
            WorkOrderDigestForm::CURRENT,
            &self.digest_body(scope, actor),
        )?)
    }

    /// The exact identity of this offer under `key`: the key and
    /// [`Self::input_digest`]. It is what a host authority fence is handed
    /// and what the order records for the step; it grants nothing.
    ///
    /// A key of the derived form ([`WORK_ORDER_DERIVED_KEY_PREFIX`]) is
    /// refused as invalid input: it is not a caller's to choose.
    pub fn input_identity(
        &self,
        key: WorkAdmissionKey,
        scope: &WorkOrderScope,
        actor: &WorkActor,
    ) -> Result<WorkAdmission, WorkOrderError> {
        Ok(WorkAdmission {
            key: caller_chosen_key(key)?,
            request_digest: self.input_digest(scope, actor)?,
        })
    }

    /// Whether this offer by `actor` is the request a stored digest was
    /// made from: `true` is a replay, `false` is other content under the
    /// same key (a conflict).
    ///
    /// The stored digest is READ: its form is taken from its own text
    /// ([`WorkOrderDigestForm::of_stored`]) and this request is hashed in
    /// that form. A digest of a form this build does not know, or of no
    /// form, is an error and never `false`: it is not this build's to call
    /// a conflict.
    pub fn matches_stored_digest(
        &self,
        scope: &WorkOrderScope,
        actor: &WorkActor,
        stored: &str,
    ) -> Result<bool, WorkOrderError> {
        let form = WorkOrderDigestForm::of_stored(stored)?;
        self.validate_for(actor)?;
        Ok(digest_in(form, &self.digest_body(scope, actor))? == stored)
    }

    /// [`Self::validate`], and the one rule that depends on who asks: the
    /// other side's order id.
    ///
    /// `counterpart_order` says that this offer is the receiving half of an
    /// order of the other side. Only the host-built counterpart actor of an
    /// admitted envelope may say so; from any other actor it is refused as
    /// invalid input. An agent's tool has no argument for it.
    pub fn validate_for(&self, actor: &WorkActor) -> Result<(), WorkOrderError> {
        self.validate()?;
        if self.terms.files.is_some() && !actor.party().is_local() {
            return Err(WorkGraphError::InvalidInput(
                "file handoffs require a local offerer".into(),
            )
            .into());
        }
        if self.counterpart_order.is_some() && actor.source() != WorkActorSource::Counterpart {
            return Err(WorkGraphError::InvalidInput(
                "only a counterpart's offer names the other side's order".to_string(),
            )
            .into());
        }
        Ok(())
    }

    fn digest_body(&self, scope: &WorkOrderScope, actor: &WorkActor) -> Value {
        let mut terms = Map::new();
        put_opt(
            &mut terms,
            "files",
            self.terms
                .files
                .as_deref()
                .map(WorkOrderFiles::digest_value),
        );
        put_opt(
            &mut terms,
            "holder_lease_seconds",
            self.terms.holder_lease_seconds.map(Value::from),
        );
        put_opt(&mut terms, "note", self.terms.note.clone().map(Value::from));
        put_opt(
            &mut terms,
            "offer_expires_at_ms",
            self.terms
                .offer_expires_at
                .map(|at| Value::from(at.timestamp_millis())),
        );

        let subject = match &self.subject {
            WorkOrderSubject::Item {
                item_id,
                item_revision,
            } => {
                let mut item = Map::new();
                item.insert("item_id".into(), item_id.as_str().into());
                item.insert("item_revision".into(), (*item_revision).into());
                single_entry("item", item)
            }
            WorkOrderSubject::Proposed(proposed) => {
                let mut item = Map::new();
                put_opt(
                    &mut item,
                    "description",
                    proposed.description.clone().map(Value::from),
                );
                item.insert("title".into(), proposed.title.as_str().into());
                single_entry("proposed", item)
            }
        };

        let mut content = Map::new();
        content.insert("acceptor".into(), self.acceptor.canonical().into());
        put_opt(
            &mut content,
            "counterpart_order",
            self.counterpart_order
                .as_ref()
                .map(|order| Value::from(order.as_str())),
        );
        content.insert("kind".into(), self.kind.as_str().into());
        put_opt(
            &mut content,
            "parent",
            self.parent.as_ref().map(|parent| {
                let mut map = Map::new();
                map.insert("item_id".into(), parent.item_id.as_str().into());
                put_opt(
                    &mut map,
                    "order_id",
                    parent.order_id.as_ref().map(|id| Value::from(id.as_str())),
                );
                Value::Object(map)
            }),
        );
        content.insert("protocol".into(), self.protocol.into());
        content.insert("subject".into(), subject);
        put_opt(
            &mut content,
            "supersedes",
            self.supersedes.as_ref().map(|id| Value::from(id.as_str())),
        );
        content.insert("terms".into(), Value::Object(terms));

        digest_envelope(
            WorkOrderInputKind::Offer,
            scope,
            actor,
            None,
            Value::Object(content),
        )
    }
}

/// What a party asks of an existing order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum WorkOrderInput {
    /// The intended acceptor accepts.
    #[non_exhaustive]
    Accept {},
    /// The intended acceptor declines.
    #[non_exhaustive]
    Decline {
        /// Why.
        reason: WorkOrderReason,
    },
    /// A withdrawal before a decision. The offerer's ends an offer made to
    /// a party of this graph. Of an offer made to the other side of an
    /// exchange it is a request to take the offer back: a step of its own
    /// that ends nothing and is recorded as
    /// [`WorkOrderInputKind::TakeBack`]; the other side's own withdraw of
    /// that order then ends it.
    #[non_exhaustive]
    Withdraw {
        /// Why, if stated. A reason that says nothing (no typed cause, no
        /// note) is the same as none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<WorkOrderReason>,
    },
    /// The holder closes the accepted order.
    #[non_exhaustive]
    Close {
        /// A proposed link to the registered output of a file assignment.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_result: Option<Box<WorkOrderFileResult>>,
        /// The outcome. [`WorkOrderCloseOutcome::HandedOver`] cannot be
        /// requested.
        outcome: WorkOrderCloseOutcome,
        /// The evidence the closure is bound to; required for
        /// [`WorkOrderCloseOutcome::Completed`].
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        evidence: Vec<WorkOrderEvidenceRef>,
        /// Why, for an unsuccessful closure. A reason that says nothing is
        /// the same as none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<WorkOrderReason>,
        /// What the ordered work came to, for the other party of the
        /// order, on a [`WorkOrderCloseOutcome::Completed`] closure only:
        /// a short text in the holder's words, kept on the closure
        /// ([`WorkOrderClosure::result`]). Untrusted content, never an
        /// instruction. The evidence a closure is bound to stays with the
        /// holder, so across an exchange this text is what the other party
        /// reads of the result. A closure without success states its
        /// reason and takes no result.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<String>,
    },
    /// The offerer, or an operator of the host, ends an accepted order
    /// whose holder is gone or holds the subject no longer. An operator is
    /// a principal the host marked as one when it bound it; any other
    /// principal is a party of the order or nobody.
    ///
    /// It ends nothing a live holder holds. What the commit records follows
    /// from what it finds, never from the request: a holder that no longer
    /// holds the item is a lapse ([`WorkOrderInputKind::Lapse`]); a holder
    /// that still has the item's claim and whose seat the host KNOWS to
    /// have ended ([`WorkSeatEndFact::Ended`]) is a sever
    /// ([`WorkOrderInputKind::Sever`], cause
    /// [`WorkOrderSeverCause::PartySeatEnded`]), and the item's claim is
    /// released. A host that cannot tell ends nothing. Either way the
    /// decision names the party that asked.
    #[non_exhaustive]
    Sever {
        /// Why, if stated. A reason that says nothing is the same as none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<WorkOrderReason>,
    },
}

impl WorkOrderInput {
    /// The intended acceptor accepts.
    pub const fn accept() -> Self {
        Self::Accept {}
    }

    /// The intended acceptor declines, for `reason`.
    pub const fn decline(reason: WorkOrderReason) -> Self {
        Self::Decline { reason }
    }

    /// A withdrawal, stating no reason.
    pub const fn withdraw() -> Self {
        Self::Withdraw { reason: None }
    }

    /// A withdrawal, for `reason`.
    pub const fn withdraw_because(reason: WorkOrderReason) -> Self {
        Self::Withdraw {
            reason: Some(reason),
        }
    }

    /// The holder closes with `outcome`, bound to `evidence`.
    pub const fn close(
        outcome: WorkOrderCloseOutcome,
        evidence: Vec<WorkOrderEvidenceRef>,
    ) -> Self {
        Self::Close {
            file_result: None,
            outcome,
            evidence,
            reason: None,
            result: None,
        }
    }

    /// The holder closes with `outcome`, bound to `evidence`, for `reason`.
    pub const fn close_because(
        outcome: WorkOrderCloseOutcome,
        evidence: Vec<WorkOrderEvidenceRef>,
        reason: WorkOrderReason,
    ) -> Self {
        Self::Close {
            file_result: None,
            outcome,
            evidence,
            reason: Some(reason),
            result: None,
        }
    }

    /// The holder closes with `outcome`, bound to `evidence`, with every
    /// optional part as given: the `reason` of a closure without success,
    /// and the `result` text of a completed one for the other party. This
    /// is the form that carries a closure as it was made, for a host that
    /// mirrors one side's closure to the other side of an exchange.
    pub const fn close_with(
        outcome: WorkOrderCloseOutcome,
        evidence: Vec<WorkOrderEvidenceRef>,
        reason: Option<WorkOrderReason>,
        result: Option<String>,
    ) -> Self {
        Self::Close {
            file_result: None,
            outcome,
            evidence,
            reason,
            result,
        }
    }

    /// Complete a file assignment with the corresponding registration and evidence.
    pub fn complete_with_file(
        evidence: Vec<WorkOrderEvidenceRef>,
        result: Option<String>,
        file_result: WorkOrderFileResult,
    ) -> Self {
        Self::Close {
            outcome: WorkOrderCloseOutcome::Completed,
            evidence,
            reason: None,
            result,
            file_result: Some(Box::new(file_result)),
        }
    }

    /// End an accepted order whose holder is gone or holds the subject no
    /// longer, stating no reason.
    pub const fn sever() -> Self {
        Self::Sever { reason: None }
    }

    /// End an accepted order whose holder is gone or holds the subject no
    /// longer, for `reason`.
    pub const fn sever_because(reason: WorkOrderReason) -> Self {
        Self::Sever {
            reason: Some(reason),
        }
    }

    /// The input kind the request states. For [`Self::Sever`] the commit
    /// may record a lapse instead, where that is what it finds.
    pub const fn kind(&self) -> WorkOrderInputKind {
        match self {
            Self::Accept {} => WorkOrderInputKind::Accept,
            Self::Decline { .. } => WorkOrderInputKind::Decline,
            Self::Withdraw { .. } => WorkOrderInputKind::Withdraw,
            Self::Close { .. } => WorkOrderInputKind::Close,
            Self::Sever { .. } => WorkOrderInputKind::Sever,
        }
    }

    /// The operation this input is.
    pub const fn operation(&self) -> WorkOrderOperation {
        match self {
            Self::Accept {} => WorkOrderOperation::Accept,
            Self::Decline { .. } => WorkOrderOperation::Decline,
            Self::Withdraw { .. } => WorkOrderOperation::Withdraw,
            Self::Close { .. } => WorkOrderOperation::Close,
            Self::Sever { .. } => WorkOrderOperation::Sever,
        }
    }
}

/// A request to make one input on an existing order.
///
/// **Content only.** Who makes the input is the bound [`WorkActor`]; whether
/// it may is decided against the order (the intended acceptor accepts,
/// declines and closes; the offerer withdraws, and so does the other side
/// of an exchange where the offerer asked it to take the offer back).
/// `expected_version` is the order version the caller read.
///
/// Build one with [`WorkOrderInputRequest::new`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkOrderInputRequest {
    /// Realm, when the caller states it; otherwise the service's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    /// Namespace, when the caller states it; otherwise the service's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    /// The order.
    pub order_id: WorkOrderId,
    /// The order version the caller read.
    pub expected_version: u64,
    /// The input.
    pub input: WorkOrderInput,
}

impl WorkOrderInputRequest {
    /// `input` on `order_id` at `expected_version`, in the service's own
    /// scope.
    pub const fn new(order_id: WorkOrderId, expected_version: u64, input: WorkOrderInput) -> Self {
        Self {
            realm_id: None,
            namespace: None,
            order_id,
            expected_version,
            input,
        }
    }

    /// The same request with an explicit scope.
    #[must_use]
    pub fn with_scope(mut self, realm_id: impl Into<String>, namespace: WorkNamespace) -> Self {
        self.realm_id = Some(realm_id.into());
        self.namespace = Some(namespace);
        self
    }

    /// The operation this request asks for: the operation of its input.
    pub const fn operation(&self) -> WorkOrderOperation {
        self.input.operation()
    }

    /// Check the request's own shape, before any store is read.
    ///
    /// Refused: a completed closure without evidence
    /// ([`WorkOrderRefusal::EvidenceRequired`]). Invalid: a requested
    /// hand-over, a blank or oversized evidence reference, an empty or
    /// oversized note, an empty or oversized result text, and a result
    /// text on a closure that is not completed.
    pub fn validate(&self) -> Result<(), WorkOrderError> {
        match &self.input {
            WorkOrderInput::Accept {} => {}
            WorkOrderInput::Decline { reason } => reason.validate()?,
            WorkOrderInput::Withdraw { reason } | WorkOrderInput::Sever { reason } => {
                if let Some(reason) = reason {
                    reason.validate()?;
                }
            }
            WorkOrderInput::Close {
                outcome,
                evidence,
                reason,
                result,
                file_result,
            } => {
                if let Some(file_result) = file_result {
                    file_result.validate(*outcome, evidence)?;
                }
                if result.is_some() && *outcome != WorkOrderCloseOutcome::Completed {
                    return Err(WorkGraphError::InvalidInput(
                        "a result text is stated on a completed closure only; a closure without success states its reason"
                            .to_string(),
                    )
                    .into());
                }
                optional_text(
                    "work order result",
                    result.as_deref(),
                    WORK_ORDER_NOTE_MAX_BYTES,
                )?;
                if *outcome == WorkOrderCloseOutcome::HandedOver {
                    return Err(WorkGraphError::InvalidInput(
                        "a hand-over is recorded by the acceptance of a successor order and cannot be requested"
                            .to_string(),
                    )
                    .into());
                }
                if *outcome == WorkOrderCloseOutcome::Completed && evidence.is_empty() {
                    return Err(WorkOrderRefusal::EvidenceRequired.into());
                }
                for reference in evidence {
                    reference.validate()?;
                }
                if let Some(reason) = reason {
                    reason.validate()?;
                }
            }
        }
        Ok(())
    }

    /// [`Self::validate`], and the one rule that depends on who asks: the
    /// form of a closure's evidence.
    ///
    /// A holder of this graph binds its closure to evidence on the subject
    /// item, by id; a digest it typed is not evidence of anything here. A
    /// counterpart's mirrored closure carries digests, because the other
    /// side's evidence ids name nothing in this graph. Either form from the
    /// wrong kind of actor is refused
    /// ([`WorkOrderRefusal::EvidenceUnknown`], naming the reference).
    pub fn validate_for(&self, actor: &WorkActor) -> Result<(), WorkOrderError> {
        self.validate()?;
        if let WorkOrderInput::Close { evidence, .. } = &self.input {
            let by_counterpart = actor.source() == WorkActorSource::Counterpart;
            for reference in evidence {
                let is_digest = matches!(reference, WorkOrderEvidenceRef::CounterpartDigest { .. });
                if is_digest != by_counterpart {
                    return Err(WorkOrderRefusal::EvidenceUnknown {
                        evidence_id: reference.name().to_string(),
                    }
                    .into());
                }
            }
        }
        Ok(())
    }

    /// The canonical digest of this input by `actor` in `scope`.
    ///
    /// Hashed exactly as [`OfferWorkOrderRequest::input_digest`] describes
    /// (domain string, one zero byte, canonical JSON with absent fields
    /// omitted), over this body:
    ///
    /// ```text
    /// { "actor": <canonical key of the bound actor's party>,
    ///   "content": <see below>,
    ///   "expected_version": <integer>,
    ///   "input": "accept" | "decline" | "withdraw" | "close" | "sever",
    ///   "namespace": <text>,
    ///   "order_id": <text>,
    ///   "realm_id": <text> }
    /// ```
    ///
    /// with `content`:
    ///
    /// ```text
    /// accept:   { }
    /// decline:  { "reason": { "code": <text>, "note": <text, if set> } }
    /// withdraw: { "reason": { ... }, if set }
    /// sever:    { "reason": { ... }, if set }
    /// close:    { "evidence": [ { "evidence_id": <text>, "kind": "item" }
    ///                         | { "digest": <text>, "evidence_kind": <text>,
    ///                             "kind": "counterpart_digest" }, ... ],
    ///             "outcome": <text>,
    ///             "reason": { ... }, if set,
    ///             "result": <text>, if set }
    /// ```
    ///
    /// The evidence array is always written for a closure, in the order
    /// given.
    ///
    /// Only a request that passes [`Self::validate_for`] has a digest; the
    /// check runs first, here.
    pub fn input_digest(
        &self,
        scope: &WorkOrderScope,
        actor: &WorkActor,
    ) -> Result<String, WorkOrderError> {
        self.validate_for(actor)?;
        Ok(digest_in(
            WorkOrderDigestForm::CURRENT,
            &self.digest_body(scope, actor),
        )?)
    }

    /// The exact identity of this input under `key`: the key and
    /// [`Self::input_digest`]. It grants nothing. A key of the derived form
    /// ([`WORK_ORDER_DERIVED_KEY_PREFIX`]) is refused as invalid input.
    pub fn input_identity(
        &self,
        key: WorkAdmissionKey,
        scope: &WorkOrderScope,
        actor: &WorkActor,
    ) -> Result<WorkAdmission, WorkOrderError> {
        Ok(WorkAdmission {
            key: caller_chosen_key(key)?,
            request_digest: self.input_digest(scope, actor)?,
        })
    }

    /// Whether this input by `actor` is the request a stored digest was made
    /// from; see [`OfferWorkOrderRequest::matches_stored_digest`].
    pub fn matches_stored_digest(
        &self,
        scope: &WorkOrderScope,
        actor: &WorkActor,
        stored: &str,
    ) -> Result<bool, WorkOrderError> {
        let form = WorkOrderDigestForm::of_stored(stored)?;
        self.validate_for(actor)?;
        Ok(digest_in(form, &self.digest_body(scope, actor))? == stored)
    }

    /// The reason this input states, in the one form a decision record
    /// keeps and the digest hashes.
    ///
    /// A decline always has one. On a withdrawal and on a closure a reason
    /// may be left out, and one that says nothing (no code beyond
    /// unspecified, no note) IS left out: the commit records `None` for it,
    /// never the empty reason, so one meaning has one stored form as it has
    /// one digest.
    pub fn stated_reason(&self) -> Option<&WorkOrderReason> {
        match &self.input {
            WorkOrderInput::Accept {} => None,
            WorkOrderInput::Decline { reason } => Some(reason),
            WorkOrderInput::Withdraw { reason }
            | WorkOrderInput::Close { reason, .. }
            | WorkOrderInput::Sever { reason } => {
                reason.as_ref().filter(|reason| !reason.says_nothing())
            }
        }
    }

    fn digest_body(&self, scope: &WorkOrderScope, actor: &WorkActor) -> Value {
        // The reason is hashed as it is stored: one meaning, one digest.
        let stated = self.stated_reason().map(reason_value);
        let mut content = Map::new();
        match &self.input {
            WorkOrderInput::Accept {} => {}
            WorkOrderInput::Decline { .. }
            | WorkOrderInput::Withdraw { .. }
            | WorkOrderInput::Sever { .. } => {
                put_opt(&mut content, "reason", stated);
            }
            WorkOrderInput::Close {
                outcome,
                evidence,
                reason: _,
                result,
                file_result,
            } => {
                put_opt(
                    &mut content,
                    "file_result",
                    file_result
                        .as_deref()
                        .map(WorkOrderFileResult::digest_value),
                );
                content.insert(
                    "evidence".into(),
                    Value::Array(evidence.iter().map(evidence_value).collect()),
                );
                content.insert("outcome".into(), outcome.as_str().into());
                put_opt(&mut content, "reason", stated);
                // Written only where one is stated: a closure without a
                // result has the digest it had before the member existed.
                put_opt(&mut content, "result", result.clone().map(Value::from));
            }
        }
        digest_envelope(
            self.input.kind(),
            scope,
            actor,
            Some((&self.order_id, self.expected_version)),
            Value::Object(content),
        )
    }
}

canonical_text_newtype!(
    /// The host's own name for one revocation: what a sever is made under.
    ///
    /// Core records it and never interprets it. One reference can revoke an
    /// exchange that holds many orders, and two hosts' references can be the
    /// same text, so the key of a sever is never the reference alone; see
    /// [`SeverWorkOrderRequest::sever_key`].
    WorkOrderSeverReference,
    "work order sever reference",
    any_char
);

/// Whose reference a sever is made under.
///
/// The service binds it from the path the request arrives on, as it binds
/// an actor. It has no wire form and no request has a field for it, so no
/// caller states it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkOrderSeverOrigin {
    /// This host's own act: it withdraws an exchange it declares.
    ThisHost,
    /// The other host's withdrawal, carried through the exchange. It is
    /// admitted as any inbound input of that order is: only for an order of
    /// the exchange it arrives through, and only from that exchange's other
    /// side.
    #[non_exhaustive]
    Carried {
        /// The exchange the sever arrived through.
        exchange: WorkExchangeId,
        /// The generation of that exchange's declaration.
        generation: u64,
    },
}

impl WorkOrderSeverOrigin {
    /// A sever the other host carried through `exchange`, at `generation`
    /// of its declaration.
    pub const fn carried(exchange: WorkExchangeId, generation: u64) -> Self {
        Self::Carried {
            exchange,
            generation,
        }
    }

    /// One unambiguous text key: `host` for this host's own act,
    /// `exchange@<generation>:<exchange>` for a carried sever. The key and
    /// the digest of a sever hash it, so this host's reference and an equal
    /// text of the other host's are two references.
    pub fn canonical(&self) -> String {
        match self {
            Self::ThisHost => "host".to_string(),
            Self::Carried {
                exchange,
                generation,
            } => format!("exchange@{generation}:{exchange}"),
        }
    }
}

/// The front of every key this module derives: `order-derived:`.
///
/// A key of this form is made by a derivation of this module and by nothing
/// else. No caller may choose one: a request refuses it as its own key
/// ([`OfferWorkOrderRequest::input_identity`],
/// [`WorkOrderInputRequest::input_identity`]), so no party can record,
/// under a text it worked out, the key a host's sever will need.
pub const WORK_ORDER_DERIVED_KEY_PREFIX: &str = "order-derived:";

/// Whether `key` has the form only a derivation of this module makes.
pub fn is_derived_order_key(key: &WorkAdmissionKey) -> bool {
    key.as_str().starts_with(WORK_ORDER_DERIVED_KEY_PREFIX)
}

/// A key a caller chose: any key but one of the derived form.
///
/// The check reads the key as it is stated, and that is the form it is
/// stored and compared in: a [`WorkAdmissionKey`] is refused when it is
/// built, never trimmed, folded or rewritten, so no other text becomes the
/// derived form afterwards. A store that normalized keys would have to make
/// this check on the normalized text.
fn caller_chosen_key(key: WorkAdmissionKey) -> Result<WorkAdmissionKey, WorkGraphError> {
    if is_derived_order_key(&key) {
        return Err(WorkGraphError::InvalidInput(
            "a derived work order key is made by a derivation and is not a caller's to choose"
                .to_string(),
        ));
    }
    Ok(key)
}

/// Domain string of the key of a sever made for a withdrawal. It is hashed
/// first, followed by one zero byte and the canonical body; see
/// [`SeverWorkOrderRequest::sever_key`].
pub const WORK_ORDER_WITHDRAWAL_SEVER_KEY_DOMAIN: &str =
    "meerkat-workgraph.order-sever-key.withdrawal.v1";

/// Domain string of the key of a sever made for a closed protocol; see
/// [`closed_protocol_sever_key`].
pub const WORK_ORDER_CLOSED_PROTOCOL_SEVER_KEY_DOMAIN: &str =
    "meerkat-workgraph.order-sever-key.closed-protocol.v1";

/// The host's request to sever one half of an order: its withdrawal of the
/// exchange the order is a half of.
///
/// **Content only, and no cause.** It names the order and the host's
/// reference for the revocation. Why a half is severed is never stated by a
/// caller: a sever committed for this request records
/// [`WorkOrderSeverCause::ExchangeWithdrawn`], which follows from the
/// request itself ([`WorkOrderSeverSource::WithdrawalRequest`]), and a
/// request that states a cause does not decode. No actor is bound to it,
/// since a sever is made by no party. It names no order version: a host act
/// is not made against a version a party read, and a repeat settles by its
/// key.
///
/// Whose reference it is, this host's or the other host's carried through
/// an exchange, is a [`WorkOrderSeverOrigin`] that the service binds. The
/// request has no field for it.
///
/// Build one with [`SeverWorkOrderRequest::new`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SeverWorkOrderRequest {
    /// Realm, when the host states it; otherwise the service's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    /// Namespace, when the host states it; otherwise the service's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    /// The order whose half is severed.
    pub order_id: WorkOrderId,
    /// The host's reference for the revocation.
    pub reference: WorkOrderSeverReference,
}

impl SeverWorkOrderRequest {
    /// The operation this request asks for.
    pub const OPERATION: WorkOrderOperation = WorkOrderOperation::Sever;

    /// A sever of `order_id` under `reference`, in the service's own scope.
    pub const fn new(order_id: WorkOrderId, reference: WorkOrderSeverReference) -> Self {
        Self {
            realm_id: None,
            namespace: None,
            order_id,
            reference,
        }
    }

    /// The same request with an explicit scope.
    #[must_use]
    pub fn with_scope(mut self, realm_id: impl Into<String>, namespace: WorkNamespace) -> Self {
        self.realm_id = Some(realm_id.into());
        self.namespace = Some(namespace);
        self
    }

    /// The key of this sever. It is derived, never chosen by a caller.
    ///
    /// SHA-256 over [`WORK_ORDER_WITHDRAWAL_SEVER_KEY_DOMAIN`], one zero
    /// byte and the canonical JSON (as [`OfferWorkOrderRequest::input_digest`]
    /// describes it) of this body:
    ///
    /// ```text
    /// { "namespace": <text>,
    ///   "order_id": <text>,
    ///   "origin": <canonical key of whose reference it is>,
    ///   "realm_id": <text>,
    ///   "reference": <text> }
    /// ```
    ///
    /// written as `order-derived:sever-withdrawal:v1:sha256:<hex>`, a form no
    /// caller may choose ([`WORK_ORDER_DERIVED_KEY_PREFIX`]). The key holds
    /// the half (the order), the reference and whose reference it is: two
    /// orders severed under one reference have two keys, this host's
    /// reference and an equal text of the other host's have two keys, and a
    /// repeat of one sever settles once.
    pub fn sever_key(
        &self,
        scope: &WorkOrderScope,
        origin: &WorkOrderSeverOrigin,
    ) -> Result<WorkAdmissionKey, WorkOrderError> {
        let mut body = Map::new();
        body.insert("namespace".into(), scope.namespace.as_str().into());
        body.insert("order_id".into(), self.order_id.as_str().into());
        body.insert("origin".into(), origin.canonical().into());
        body.insert("realm_id".into(), scope.realm_id.as_str().into());
        body.insert("reference".into(), self.reference.as_str().into());
        Ok(derived_sever_key(
            WORK_ORDER_WITHDRAWAL_SEVER_KEY_DOMAIN,
            "sever-withdrawal",
            &Value::Object(body),
        )?)
    }

    /// The canonical digest of this sever in `scope`, made under `origin`.
    ///
    /// Hashed exactly as [`OfferWorkOrderRequest::input_digest`] describes
    /// (domain string, one zero byte, canonical JSON), over this body, which
    /// holds whose reference it is where a party's input holds its actor:
    ///
    /// ```text
    /// { "content": { "reference": <text> },
    ///   "input": "sever",
    ///   "namespace": <text>,
    ///   "order_id": <text>,
    ///   "origin": <canonical key of whose reference it is>,
    ///   "realm_id": <text> }
    /// ```
    pub fn input_digest(
        &self,
        scope: &WorkOrderScope,
        origin: &WorkOrderSeverOrigin,
    ) -> Result<String, WorkOrderError> {
        Ok(digest_in(
            WorkOrderDigestForm::CURRENT,
            &self.digest_body(scope, origin),
        )?)
    }

    /// The exact identity of this sever: its derived key
    /// ([`Self::sever_key`]) and [`Self::input_digest`]. It is what the
    /// store's one mechanism for a repeated key compares; it grants nothing.
    pub fn input_identity(
        &self,
        scope: &WorkOrderScope,
        origin: &WorkOrderSeverOrigin,
    ) -> Result<WorkAdmission, WorkOrderError> {
        Ok(WorkAdmission {
            key: self.sever_key(scope, origin)?,
            request_digest: self.input_digest(scope, origin)?,
        })
    }

    /// Whether this sever under `origin` is the request a stored digest was
    /// made from; see [`OfferWorkOrderRequest::matches_stored_digest`].
    pub fn matches_stored_digest(
        &self,
        scope: &WorkOrderScope,
        origin: &WorkOrderSeverOrigin,
        stored: &str,
    ) -> Result<bool, WorkOrderError> {
        let form = WorkOrderDigestForm::of_stored(stored)?;
        Ok(digest_in(form, &self.digest_body(scope, origin))? == stored)
    }

    fn digest_body(&self, scope: &WorkOrderScope, origin: &WorkOrderSeverOrigin) -> Value {
        let mut content = Map::new();
        content.insert("reference".into(), self.reference.as_str().into());
        let mut body = Map::new();
        body.insert("content".into(), Value::Object(content));
        body.insert("input".into(), WorkOrderInputKind::Sever.as_str().into());
        body.insert("namespace".into(), scope.namespace.as_str().into());
        body.insert("order_id".into(), self.order_id.as_str().into());
        body.insert("origin".into(), origin.canonical().into());
        body.insert("realm_id".into(), scope.realm_id.as_str().into());
        Value::Object(body)
    }
}

/// The key of a sever made for a verified answer that the other side has
/// closed the exchange for the protocol a half was offered under. It is
/// derived, never chosen by a caller.
///
/// SHA-256 over [`WORK_ORDER_CLOSED_PROTOCOL_SEVER_KEY_DOMAIN`], one zero
/// byte and the canonical JSON of this body:
///
/// ```text
/// { "exchange": <text>,
///   "namespace": <text>,
///   "order_id": <text>,
///   "order_version": <integer>,
///   "protocol": <integer>,
///   "realm_id": <text> }
/// ```
///
/// written as `order-derived:sever-closed-protocol:v1:sha256:<hex>`, a form
/// no caller may choose ([`WORK_ORDER_DERIVED_KEY_PREFIX`]). The key holds
/// the half and the closure stated, so two verified answers to two pushes
/// of one half have one key and settle once.
///
/// It takes plain parts. The value that proves them is the cross-mob
/// verification's and is not a type of this module; the one caller of this
/// function is the commit that takes that value.
pub fn closed_protocol_sever_key(
    scope: &WorkOrderScope,
    exchange: &WorkExchangeId,
    protocol: u32,
    order_id: &WorkOrderId,
    order_version: u64,
) -> Result<WorkAdmissionKey, WorkOrderError> {
    let mut body = Map::new();
    body.insert("exchange".into(), exchange.as_str().into());
    body.insert("namespace".into(), scope.namespace.as_str().into());
    body.insert("order_id".into(), order_id.as_str().into());
    body.insert("order_version".into(), order_version.into());
    body.insert("protocol".into(), protocol.into());
    body.insert("realm_id".into(), scope.realm_id.as_str().into());
    Ok(derived_sever_key(
        WORK_ORDER_CLOSED_PROTOCOL_SEVER_KEY_DOMAIN,
        "sever-closed-protocol",
        &Value::Object(body),
    )?)
}

/// A sever's key: `order-derived:<label>:v1:sha256:<hex>`, the SHA-256 over
/// `domain`, one zero byte and the canonical JSON of `body`. This is the
/// one place that writes a key of the derived form.
fn derived_sever_key(
    domain: &str,
    label: &str,
    body: &Value,
) -> Result<WorkAdmissionKey, WorkGraphError> {
    let canonical = canonical_input_bytes(body)?;
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update([0u8]);
    hasher.update(&canonical);
    let prefix = WORK_ORDER_DERIVED_KEY_PREFIX;
    let digest = hasher.finalize();
    WorkAdmissionKey::new(format!("{prefix}{label}:v1:sha256:{digest:x}"))
}

/// The part the bound actor plays in an order, for a read of its own
/// orders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkOrderRole {
    /// The actor is the order's intended acceptor.
    Acceptor,
    /// The actor offered the order.
    Offerer,
    /// The actor holds the order: it accepted it and the order is accepted.
    Holder,
}

impl WorkOrderRole {
    /// The wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Acceptor => "acceptor",
            Self::Offerer => "offerer",
            Self::Holder => "holder",
        }
    }
}

/// Selects orders for a read.
///
/// A read grants nothing and writes nothing. Like every request shape it
/// holds no seat and no declaration generation: `mine` selects by the BOUND
/// ACTOR'S own party, which the service takes from the actor and compares
/// seat included, so `mine` = acceptor with `states` = offered is "what is
/// pending for me" and never lists an order of an earlier seat of the same
/// name. `acceptor` and `offerer` select by designation, whatever seat the
/// record pinned.
///
/// Start from [`WorkOrderFilter::default`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkOrderFilter {
    /// Realm; the service's own when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    /// Namespace; the service's own when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    /// Orders in which the bound actor itself plays this part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mine: Option<WorkOrderRole>,
    /// Orders whose intended acceptor has this designation, in any seat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptor: Option<WorkOrderDesignation>,
    /// Orders offered under this designation, in any seat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offerer: Option<WorkOrderDesignation>,
    /// Orders about this item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<WorkItemId>,
    /// Orders delegated under this parent item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_item_id: Option<WorkItemId>,
    /// Orders that are a half of this exchange.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange: Option<WorkExchangeId>,
    /// The order that is the receiving half of this order of the other side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counterpart_order: Option<WorkCounterpartOrderRef>,
    /// Orders in one of these states; every state when empty.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub states: BTreeSet<WorkOrderState>,
    /// At most this many orders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Continue after this cursor of an earlier page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

fn put_opt(map: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        map.insert(key.to_string(), value);
    }
}

fn single_entry(key: &str, entry: Map<String, Value>) -> Value {
    let mut map = Map::new();
    map.insert(key.to_string(), Value::Object(entry));
    Value::Object(map)
}

fn reason_value(reason: &WorkOrderReason) -> Value {
    let mut map = Map::new();
    map.insert("code".into(), reason.code.as_str().into());
    put_opt(&mut map, "note", reason.note.clone().map(Value::from));
    Value::Object(map)
}

fn evidence_value(reference: &WorkOrderEvidenceRef) -> Value {
    let mut map = Map::new();
    match reference {
        WorkOrderEvidenceRef::Item { evidence_id } => {
            map.insert("evidence_id".into(), evidence_id.as_str().into());
            map.insert("kind".into(), "item".into());
        }
        WorkOrderEvidenceRef::CounterpartDigest {
            evidence_kind,
            digest,
        } => {
            map.insert("digest".into(), digest.as_str().into());
            map.insert("evidence_kind".into(), evidence_kind.as_str().into());
            map.insert("kind".into(), "counterpart_digest".into());
        }
    }
    Value::Object(map)
}

fn digest_envelope(
    input: WorkOrderInputKind,
    scope: &WorkOrderScope,
    actor: &WorkActor,
    order: Option<(&WorkOrderId, u64)>,
    content: Value,
) -> Value {
    let mut body = Map::new();
    body.insert("actor".into(), actor.party().canonical().into());
    body.insert("content".into(), content);
    if let Some((order_id, expected_version)) = order {
        body.insert("expected_version".into(), expected_version.into());
        body.insert("order_id".into(), order_id.as_str().into());
    }
    body.insert("input".into(), input.as_str().into());
    body.insert("namespace".into(), scope.namespace.as_str().into());
    body.insert("realm_id".into(), scope.realm_id.as_str().into());
    Value::Object(body)
}

/// Write `value` as canonical JSON: keys in ascending byte order, no
/// whitespace, integers only. The order is imposed here, so it does not
/// depend on how `serde_json` happens to keep a map.
fn write_canonical_json(value: &Value, out: &mut Vec<u8>) -> Result<(), WorkGraphError> {
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(flag) => out.extend_from_slice(if *flag {
            b"true".as_slice()
        } else {
            b"false".as_slice()
        }),
        Value::Number(number) => {
            if !(number.is_u64() || number.is_i64()) {
                return Err(WorkGraphError::InvalidInput(
                    "a work order digest body holds integers only".to_string(),
                ));
            }
            out.extend_from_slice(number.to_string().as_bytes());
        }
        Value::String(text) => write_canonical_string(text, out)?,
        Value::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                write_canonical_json(item, out)?;
            }
            out.push(b']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by_key(|entry| entry.0.as_bytes());
            out.push(b'{');
            for (index, (key, entry)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                write_canonical_string(key, out)?;
                out.push(b':');
                write_canonical_json(entry, out)?;
            }
            out.push(b'}');
        }
    }
    Ok(())
}

fn write_canonical_string(text: &str, out: &mut Vec<u8>) -> Result<(), WorkGraphError> {
    serde_json::to_writer(out, text).map_err(|error| {
        WorkGraphError::InvalidInput(format!(
            "a work order digest string is not encodable: {error}"
        ))
    })
}

fn canonical_input_bytes(body: &Value) -> Result<Vec<u8>, WorkGraphError> {
    let mut bytes = Vec::new();
    write_canonical_json(body, &mut bytes)?;
    Ok(bytes)
}

fn digest_in(form: WorkOrderDigestForm, body: &Value) -> Result<String, WorkGraphError> {
    match form {
        WorkOrderDigestForm::V1 => {
            let canonical = canonical_input_bytes(body)?;
            let mut hasher = Sha256::new();
            hasher.update(WORK_ORDER_INPUT_DIGEST_DOMAIN.as_bytes());
            hasher.update([0u8]);
            hasher.update(&canonical);
            Ok(format!("{}:sha256:{:x}", form.name(), hasher.finalize()))
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use chrono::TimeZone;
    use serde_json::json;

    use super::*;

    const INCARNATION: &str = "0190a7c8-1111-4222-8333-444455556666";
    const LATER_INCARNATION: &str = "0190a7c8-9999-4aaa-8bbb-ccccddddeeee";

    fn incarnation() -> MobIncarnationId {
        INCARNATION.parse().expect("incarnation")
    }

    /// The lead sits in generation 3 of its identity, the reviewer in 1.
    fn lead_seat() -> WorkMemberSeat {
        WorkMemberSeat::new(incarnation(), 3)
    }

    fn reviewer_seat() -> WorkMemberSeat {
        WorkMemberSeat::new(incarnation(), 1)
    }

    fn lead() -> WorkOwnerKey {
        WorkOwnerKey::mob_agent("alpha", "lead").expect("lead key")
    }

    fn reviewer() -> WorkOwnerKey {
        WorkOwnerKey::mob_agent("alpha", "reviewer").expect("reviewer key")
    }

    fn lead_actor() -> WorkActor {
        WorkActor::mob_member(lead(), lead_seat()).expect("lead actor")
    }

    fn reviewer_actor() -> WorkActor {
        WorkActor::mob_member(reviewer(), reviewer_seat()).expect("reviewer actor")
    }

    fn exchange() -> WorkExchangeId {
        WorkExchangeId::new("ops-to-research").expect("exchange id")
    }

    /// The other side of the exchange, admitted under generation 4 of its
    /// declaration.
    fn counterpart_actor() -> WorkActor {
        WorkActor::counterpart(
            exchange(),
            4,
            WorkCounterpartPartyRef::new("ops").expect("party ref"),
        )
    }

    fn lead_party_json() -> Value {
        json!({
            "kind": "local",
            "key": {"kind": "agent", "id": "mob/alpha/agent/lead"},
            "seat": {"mob_incarnation": INCARNATION, "member_generation": 3}
        })
    }

    fn reviewer_party_json() -> Value {
        json!({
            "kind": "local",
            "key": {"kind": "agent", "id": "mob/alpha/agent/reviewer"},
            "seat": {"mob_incarnation": INCARNATION, "member_generation": 1}
        })
    }

    /// The reviewer as a request designates it: by owner key and nothing
    /// else.
    fn reviewer_designation() -> WorkOrderDesignation {
        WorkOrderDesignation::local(reviewer())
    }

    fn reviewer_designation_json() -> Value {
        json!({"kind": "local", "key": {"kind": "agent", "id": "mob/alpha/agent/reviewer"}})
    }

    fn scope() -> WorkOrderScope {
        WorkOrderScope::new("mob.alpha", WorkNamespace::default())
    }

    fn order_id() -> WorkOrderId {
        WorkOrderId::new("order_0001").expect("order id")
    }

    fn item_id() -> WorkItemId {
        WorkItemId::new("work_0001").expect("item id")
    }

    fn at(second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 24, 17, 18, second)
            .single()
            .expect("fixed time")
    }

    fn admission(key: &str, digest: &str) -> WorkAdmission {
        WorkAdmission {
            key: WorkAdmissionKey::new(key).expect("admission key"),
            request_digest: digest.to_string(),
        }
    }

    fn grant() -> WorkAuthorityBasis {
        WorkAuthorityBasis::NamespaceGrant {
            realm_id: "mob.alpha".to_string(),
            namespace: WorkNamespace::default(),
        }
    }

    fn offer_decision() -> WorkOrderDecision {
        WorkOrderDecision {
            step: WorkOrderStep::Offer,
            input: WorkOrderInputKind::Offer,
            actor: Some(lead_actor().record()),
            authority: grant(),
            identity: Some(admission("offer-key", "v1:sha256:aa")),
            order_version: 1,
            item_revision_before: None,
            item_revision_after: None,
            reason: None,
            lapse_cause: None,
            sever_cause: None,
            at: at(0),
        }
    }

    /// An accepted transfer order with its two decision records.
    fn accepted_transfer() -> WorkOrder {
        WorkOrder {
            id: order_id(),
            realm_id: "mob.alpha".to_string(),
            namespace: WorkNamespace::default(),
            protocol: WORK_ORDER_PROTOCOL,
            version: 2,
            kind: WorkOrderKind::Transfer,
            offerer: lead_actor().party().clone(),
            acceptor: reviewer_actor().party().clone(),
            subject: WorkOrderSubject::item(item_id(), 8),
            parent: None,
            terms: WorkOrderTerms::default().with_holder_lease_seconds(3600),
            state: WorkOrderState::Accepted,
            closure: None,
            supersedes: None,
            superseded_by: None,
            counterpart_order: None,
            decisions: vec![
                offer_decision(),
                WorkOrderDecision {
                    step: WorkOrderStep::Decision,
                    input: WorkOrderInputKind::Accept,
                    actor: Some(reviewer_actor().record()),
                    authority: WorkAuthorityBasis::HostFence {
                        reference: "declaration/7".to_string(),
                    },
                    identity: Some(admission("accept-key", "v1:sha256:bb")),
                    order_version: 2,
                    item_revision_before: Some(7),
                    item_revision_after: Some(8),
                    reason: None,
                    lapse_cause: None,
                    sever_cause: None,
                    at: at(30),
                },
            ],
            created_at: at(0),
            updated_at: at(30),
            terminal_at: None,
        }
    }

    fn offer_decision_json() -> Value {
        json!({
            "step": "offer",
            "input": "offer",
            "actor": {"party": lead_party_json(), "source": "mob_member"},
            "authority": {"kind": "namespace_grant", "realm_id": "mob.alpha", "namespace": "default"},
            "identity": {"key": "offer-key", "request_digest": "v1:sha256:aa"},
            "order_version": 1,
            "at": "2026-11-24T17:18:00Z"
        })
    }

    fn accepted_transfer_json() -> Value {
        json!({
            "id": "order_0001",
            "realm_id": "mob.alpha",
            "namespace": "default",
            "protocol": 1,
            "version": 2,
            "kind": "transfer",
            "offerer": lead_party_json(),
            "acceptor": reviewer_party_json(),
            "subject": {"item": {"item_id": "work_0001", "item_revision": 8}},
            "terms": {"holder_lease_seconds": 3600},
            "state": "accepted",
            "decisions": [
                offer_decision_json(),
                {
                    "step": "decision",
                    "input": "accept",
                    "actor": {"party": reviewer_party_json(), "source": "mob_member"},
                    "authority": {"kind": "host_fence", "reference": "declaration/7"},
                    "identity": {"key": "accept-key", "request_digest": "v1:sha256:bb"},
                    "order_version": 2,
                    "item_revision_before": 7,
                    "item_revision_after": 8,
                    "at": "2026-11-24T17:18:30Z"
                }
            ],
            "created_at": "2026-11-24T17:18:00Z",
            "updated_at": "2026-11-24T17:18:30Z"
        })
    }

    /// Both directions against one fixed JSON document.
    fn assert_fixed_json<T>(value: &T, fixed: &Value)
    where
        T: Serialize + serde::de::DeserializeOwned + PartialEq + fmt::Debug,
    {
        assert_eq!(&serde_json::to_value(value).expect("serialize"), fixed);
        assert_eq!(
            &serde_json::from_value::<T>(fixed.clone()).expect("deserialize"),
            value
        );
    }

    #[test]
    fn order_ids_are_minted_and_refuse_non_canonical_text() {
        let minted = WorkOrderId::generated();
        assert!(minted.as_str().starts_with("order_"));
        assert_ne!(minted, WorkOrderId::generated());
        for bad in ["", " order_1", "order_1 ", "order\n1"] {
            assert!(WorkOrderId::new(bad).is_err(), "accepted {bad:?}");
            assert!(serde_json::from_value::<WorkOrderId>(json!(bad)).is_err());
        }
        assert!(WorkOrderId::new("x".repeat(WORK_ORDER_REF_MAX_BYTES + 1)).is_err());
        assert_fixed_json(&order_id(), &json!("order_0001"));
    }

    #[test]
    fn exchange_ids_keep_a_closed_character_set() {
        assert_fixed_json(
            &WorkExchangeId::new("ops-to-research.v2_a").expect("exchange id"),
            &json!("ops-to-research.v2_a"),
        );
        for bad in [
            "",
            "ops:research",
            "ops/research",
            "ops research",
            "ops@4",
            "caf\u{e9}",
        ] {
            assert!(WorkExchangeId::new(bad).is_err(), "accepted {bad:?}");
            assert!(serde_json::from_value::<WorkExchangeId>(json!(bad)).is_err());
        }
    }

    #[test]
    fn work_actor_constructors_check_the_shape_of_their_source() {
        let member = lead_actor();
        assert_eq!(member.source(), WorkActorSource::MobMember);
        assert_eq!(member.owner_key(), Some(&lead()));
        assert_eq!(member.party().seat(), Some(lead_seat()));

        // A name that is not the mob-member shape cannot be bound as a
        // member, as an actor or as a party of a record.
        let plain_agent = WorkOwnerKey::agent("lead").expect("plain agent key");
        assert!(WorkActor::mob_member(plain_agent.clone(), lead_seat()).is_err());
        assert!(WorkOrderParty::mob_member(plain_agent.clone(), lead_seat()).is_err());
        // A member key is not a principal, and the reverse.
        assert!(WorkActor::host_principal(lead()).is_err());
        assert!(WorkActor::host_principal(plain_agent).is_err());
        let principal = WorkOwnerKey::principal("user-17").expect("principal key");
        assert!(WorkActor::mob_member(principal.clone(), lead_seat()).is_err());
        assert!(WorkOrderParty::mob_member(principal.clone(), lead_seat()).is_err());
        let person = WorkActor::host_principal(principal).expect("principal actor");
        assert_eq!(person.source(), WorkActorSource::HostPrincipal);
        assert_eq!(person.party().seat(), None);

        let other_side = counterpart_actor();
        assert_eq!(other_side.source(), WorkActorSource::Counterpart);
        assert_eq!(other_side.owner_key(), None);
        assert_eq!(other_side.party().seat(), None);
    }

    #[test]
    fn work_actor_has_no_wire_form_and_its_record_is_provenance_only() {
        // That `WorkActor` implements neither `Deserialize`, `Serialize` nor
        // `JsonSchema` is proven at compile time by the `assert_not_impl!`
        // lines under the type: this crate does not build if one is added.
        // The record a decision keeps does round-trip, and is a different
        // type with no way back.
        let record = lead_actor().record();
        assert_fixed_json(
            &record,
            &json!({"party": lead_party_json(), "source": "mob_member"}),
        );
        assert_eq!(record.party, *lead_actor().party());
    }

    #[test]
    fn a_member_of_the_same_name_in_another_seat_is_another_party() {
        let later_mob: MobIncarnationId = LATER_INCARNATION.parse().expect("later incarnation");
        let now = lead_actor();
        // The mob was created again under the same id: the member's
        // generation there may even be the same number.
        let in_recreated_mob =
            WorkActor::mob_member(lead(), WorkMemberSeat::new(later_mob, 3)).expect("later actor");
        // The member was retired and spawned again, or reset or respawned,
        // inside the one living mob: the next generation of its identity.
        let respawned_member = WorkActor::mob_member(lead(), WorkMemberSeat::new(incarnation(), 4))
            .expect("respawned actor");

        let pending = WorkOrderParty::mob_member(lead(), lead_seat()).expect("pinned party");
        let request = WorkOrderInputRequest::new(order_id(), 1, WorkOrderInput::accept());
        let digest_now = request.input_digest(&scope(), &now).expect("digest");
        for other in [&in_recreated_mob, &respawned_member] {
            // Same owner key, another party: not the intended acceptor of a
            // pending offer pinned to the first seat, and not the holder of
            // an order accepted in it.
            assert_eq!(now.owner_key(), other.owner_key());
            assert_ne!(now.party(), other.party());
            assert_ne!(pending, *other.party());
            assert_ne!(accepted_transfer().offerer, *other.party());
            assert_ne!(now.party().canonical(), other.party().canonical());
            // And another digest for the same request.
            assert_ne!(
                request.input_digest(&scope(), other).expect("digest"),
                digest_now
            );
            // A request names all of them the same way.
            assert_eq!(now.party().designation(), other.party().designation());
        }
        assert_ne!(in_recreated_mob.party(), respawned_member.party());

        // The seat the order pinned still matches the actor built in it.
        assert_eq!(pending, *now.party());

        // A counterpart admitted under a later generation of its
        // declaration is another party too.
        let redeclared = WorkActor::counterpart(
            exchange(),
            5,
            WorkCounterpartPartyRef::new("ops").expect("party ref"),
        );
        assert_ne!(counterpart_actor().party(), redeclared.party());
        assert_ne!(
            counterpart_actor().party().canonical(),
            redeclared.party().canonical()
        );
        assert_eq!(
            counterpart_actor().party().designation(),
            redeclared.party().designation()
        );
    }

    #[test]
    fn party_and_designation_keys_are_fixed_and_distinct() {
        let designation = WorkOrderDesignation::local(lead());
        assert_eq!(designation.canonical(), "local:agent:mob/alpha/agent/lead");
        let pinned = WorkOrderParty::mob_member(lead(), lead_seat()).expect("pinned party");
        assert_eq!(
            pinned.canonical(),
            "local@0190a7c8-1111-4222-8333-444455556666.3:agent:mob/alpha/agent/lead"
        );
        let principal = WorkOrderParty::local(WorkOwnerKey::principal("user-17").expect("key"))
            .expect("principal party");
        assert_eq!(principal.canonical(), "local@-:principal:user-17");
        let counterpart = counterpart_actor().party().clone();
        assert_eq!(counterpart.canonical(), "counterpart@4:ops-to-research:ops");
        let counterpart_designation = WorkOrderDesignation::counterpart(
            exchange(),
            WorkCounterpartPartyRef::new("ops").expect("party ref"),
        );
        assert_eq!(
            counterpart_designation.canonical(),
            "counterpart:ops-to-research:ops"
        );
        // An exchange id may hold a dot and digits; the generation sits
        // before the first colon, so the two cannot be confused.
        let dotted = WorkOrderDesignation::counterpart(
            WorkExchangeId::new("4.ops-to-research").expect("exchange id"),
            WorkCounterpartPartyRef::new("ops").expect("party ref"),
        );
        let keys = BTreeSet::from([
            designation.canonical(),
            pinned.canonical(),
            principal.canonical(),
            counterpart.canonical(),
            counterpart_designation.canonical(),
            dotted.canonical(),
        ]);
        assert_eq!(keys.len(), 6);
        assert_eq!(pinned.designation(), designation);
        assert_eq!(counterpart.designation(), counterpart_designation);
        assert!(designation.is_local());
        assert!(pinned.is_local());
        assert!(!counterpart.is_local());
        assert!(!counterpart_designation.is_local());

        assert_fixed_json(&pinned, &lead_party_json());
        assert_fixed_json(
            &principal,
            &json!({"kind": "local", "key": {"kind": "principal", "id": "user-17"}}),
        );
        assert_fixed_json(
            &counterpart,
            &json!({
                "kind": "counterpart",
                "exchange": "ops-to-research",
                "generation": 4,
                "party_ref": "ops"
            }),
        );
        assert_fixed_json(
            &designation,
            &json!({"kind": "local", "key": {"kind": "agent", "id": "mob/alpha/agent/lead"}}),
        );
        assert_fixed_json(
            &counterpart_designation,
            &json!({"kind": "counterpart", "exchange": "ops-to-research", "party_ref": "ops"}),
        );
        // A stored incarnation has one spelling, and a seat has no other
        // field.
        assert!(
            serde_json::from_value::<WorkOrderParty>(json!({
                "kind": "local",
                "key": {"kind": "agent", "id": "mob/alpha/agent/lead"},
                "seat": {
                    "mob_incarnation": "0190A7C8-1111-4222-8333-444455556666",
                    "member_generation": 3
                }
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<WorkMemberSeat>(json!({
                "mob_incarnation": INCARNATION,
                "member_generation": 3,
                "fence_token": 9
            }))
            .is_err()
        );
        assert_fixed_json(
            &lead_seat(),
            &json!({"mob_incarnation": INCARNATION, "member_generation": 3}),
        );
    }

    #[test]
    fn a_designation_has_no_place_for_what_the_host_binds() {
        // Neither a seat nor a declaration generation can ride a request:
        // each is an unknown field of a designation, as is anything else.
        for (smuggled, value) in [
            (
                "seat",
                json!({"mob_incarnation": INCARNATION, "member_generation": 1}),
            ),
            ("mob_incarnation", json!(INCARNATION)),
            ("member_generation", json!(1)),
            ("generation", json!(4)),
            ("source", json!("mob_member")),
        ] {
            let mut local = reviewer_designation_json();
            local
                .as_object_mut()
                .expect("designation object")
                .insert(smuggled.to_string(), value.clone());
            assert!(
                serde_json::from_value::<WorkOrderDesignation>(local).is_err(),
                "a local designation accepted `{smuggled}`"
            );
            let mut counterpart =
                json!({"kind": "counterpart", "exchange": "ops-to-research", "party_ref": "ops"});
            counterpart
                .as_object_mut()
                .expect("designation object")
                .insert(smuggled.to_string(), value);
            assert!(
                serde_json::from_value::<WorkOrderDesignation>(counterpart).is_err(),
                "a counterpart designation accepted `{smuggled}`"
            );
        }
    }

    #[test]
    fn a_stored_party_tolerates_a_later_key_and_a_designation_refuses_one() {
        // A record may have been written by a later release. A key that
        // release added at the party's own level is passed over, and the
        // party decodes to what this build knows of it.
        for party in [
            reviewer_actor().party().clone(),
            counterpart_actor().party().clone(),
        ] {
            let mut stored = serde_json::to_value(&party).expect("party json");
            stored
                .as_object_mut()
                .expect("party object")
                .insert("added_later".to_string(), json!("x"));
            assert_eq!(
                serde_json::from_value::<WorkOrderParty>(stored).expect("stored party"),
                party
            );
        }
        // A designation comes from a request: the same key is refused.
        let mut requested = reviewer_designation_json();
        requested
            .as_object_mut()
            .expect("designation object")
            .insert("added_later".to_string(), json!("x"));
        assert!(serde_json::from_value::<WorkOrderDesignation>(requested).is_err());
    }

    #[test]
    fn order_record_round_trips_fixed_json() {
        let order = accepted_transfer();
        assert_fixed_json(&order, &accepted_transfer_json());
        assert_eq!(order.holder(), Some(reviewer_actor().party()));
        assert!(order.is_live());
        assert_eq!(
            order
                .decision(WorkOrderStep::Decision)
                .map(|decision| decision.input),
            Some(WorkOrderInputKind::Accept)
        );
        assert!(order.decision(WorkOrderStep::Closure).is_none());
    }

    /// The receiving half of an exchanged assign offer, as its offer left
    /// it: a counterpart offers, nothing is created yet, and the parent is
    /// preserved.
    fn offered_child() -> WorkOrder {
        let mut order = accepted_transfer();
        order.kind = WorkOrderKind::Assign;
        order.version = 1;
        order.offerer = counterpart_actor().party().clone();
        order.subject = WorkOrderSubject::Proposed(
            ProposedWorkItem::new("Review the notes").with_description("Second pass"),
        );
        order.parent = Some(
            WorkOrderParent::new(WorkItemId::new("work_0000").expect("parent item"))
                .with_order(WorkOrderId::new("order_0000").expect("parent order")),
        );
        order.terms = WorkOrderTerms::default();
        order.state = WorkOrderState::Offered;
        order.supersedes = Some(WorkOrderId::new("order_older").expect("older order"));
        order.counterpart_order =
            Some(WorkCounterpartOrderRef::new("order_remote_9").expect("counterpart order"));
        order.decisions.truncate(1);
        order.decisions[0].actor = Some(counterpart_actor().record());
        order.updated_at = at(0);
        order
    }

    #[test]
    fn offered_child_order_of_an_exchange_round_trips_fixed_json() {
        let order = offered_child();

        let mut fixed = accepted_transfer_json();
        let object = fixed.as_object_mut().expect("order object");
        object.insert("kind".into(), json!("assign"));
        object.insert("version".into(), json!(1));
        let counterpart = json!({
            "kind": "counterpart",
            "exchange": "ops-to-research",
            "generation": 4,
            "party_ref": "ops"
        });
        object.insert("offerer".into(), counterpart.clone());
        object.insert(
            "subject".into(),
            json!({"proposed": {"title": "Review the notes", "description": "Second pass"}}),
        );
        object.insert(
            "parent".into(),
            json!({"item_id": "work_0000", "order_id": "order_0000"}),
        );
        object.remove("terms");
        object.insert("state".into(), json!("offered"));
        object.insert("supersedes".into(), json!("order_older"));
        object.insert("counterpart_order".into(), json!("order_remote_9"));
        object.insert("updated_at".into(), json!("2026-11-24T17:18:00Z"));
        let decisions = object
            .get_mut("decisions")
            .and_then(Value::as_array_mut)
            .expect("decisions");
        decisions.truncate(1);
        decisions[0]["actor"] = json!({"party": counterpart, "source": "counterpart"});

        assert_fixed_json(&order, &fixed);
        assert_eq!(order.subject.item_id(), None);
        assert_eq!(order.holder(), None);
        assert!(order.is_live());
    }

    #[test]
    fn ended_orders_round_trip_fixed_json() {
        let mut closed = accepted_transfer();
        closed.version = 3;
        closed.state = WorkOrderState::Closed;
        closed.closure = Some(WorkOrderClosure {
            file_result: None,
            outcome: WorkOrderCloseOutcome::Completed,
            evidence: vec![
                WorkOrderEvidenceRef::item("ev-1"),
                WorkOrderEvidenceRef::counterpart_digest("report", "sha256:cc"),
            ],
            successor: None,
            result: None,
        });
        closed.terminal_at = Some(at(45));
        let mut fixed = accepted_transfer_json();
        let object = fixed.as_object_mut().expect("order object");
        object.insert("version".into(), json!(3));
        object.insert("state".into(), json!("closed"));
        object.insert(
            "closure".into(),
            json!({
                "outcome": "completed",
                "evidence": [
                    {"kind": "item", "evidence_id": "ev-1"},
                    {"kind": "counterpart_digest", "evidence_kind": "report", "digest": "sha256:cc"}
                ]
            }),
        );
        object.insert("terminal_at".into(), json!("2026-11-24T17:18:45Z"));
        assert_fixed_json(&closed, &fixed);
        assert_eq!(closed.holder(), None);
        assert!(!closed.is_live());

        // A hand-over names the order the item was handed on under.
        assert_fixed_json(
            &WorkOrderClosure {
                file_result: None,
                outcome: WorkOrderCloseOutcome::HandedOver,
                evidence: Vec::new(),
                successor: Some(WorkOrderId::new("order_0002").expect("successor")),
                result: None,
            },
            &json!({"outcome": "handed_over", "successor": "order_0002"}),
        );

        // A completed closure with the holder's result text for the other
        // party: one more member, absent where none was stated.
        assert_fixed_json(
            &WorkOrderClosure {
                file_result: None,
                outcome: WorkOrderCloseOutcome::Completed,
                evidence: vec![WorkOrderEvidenceRef::item("ev-1")],
                successor: None,
                result: Some("the total is 42".to_string()),
            },
            &json!({
                "outcome": "completed",
                "evidence": [{"kind": "item", "evidence_id": "ev-1"}],
                "result": "the total is 42"
            }),
        );

        // A replaced order names its successor.
        let mut replaced = offered_child();
        replaced.state = WorkOrderState::Superseded;
        replaced.superseded_by = Some(WorkOrderId::new("order_0002").expect("successor"));
        let wire = serde_json::to_value(&replaced).expect("replaced order");
        assert_eq!(wire["state"], json!("superseded"));
        assert_eq!(wire["superseded_by"], json!("order_0002"));
        assert_eq!(
            serde_json::from_value::<WorkOrder>(wire).expect("replaced order"),
            replaced
        );

        // What a commit records when no party acted: a lapse with its
        // cause, an expiry, a hand-over. None has an actor or an identity.
        let lapse = WorkOrderDecision {
            step: WorkOrderStep::Closure,
            input: WorkOrderInputKind::Lapse,
            actor: None,
            authority: grant(),
            identity: None,
            order_version: 3,
            item_revision_before: Some(8),
            item_revision_after: Some(9),
            reason: None,
            lapse_cause: Some(WorkOrderLapseCause::HolderClaimEnded),
            sever_cause: None,
            at: at(50),
        };
        let unattended = json!({
            "step": "closure",
            "input": "lapse",
            "authority": {"kind": "namespace_grant", "realm_id": "mob.alpha", "namespace": "default"},
            "order_version": 3,
            "item_revision_before": 8,
            "item_revision_after": 9,
            "lapse_cause": "holder_claim_ended",
            "at": "2026-11-24T17:18:50Z"
        });
        assert_fixed_json(&lapse, &unattended);

        let expiry = WorkOrderDecision {
            step: WorkOrderStep::Decision,
            input: WorkOrderInputKind::Expire,
            actor: None,
            authority: grant(),
            identity: None,
            order_version: 2,
            item_revision_before: None,
            item_revision_after: None,
            reason: None,
            lapse_cause: None,
            sever_cause: None,
            at: at(50),
        };
        assert_fixed_json(
            &expiry,
            &json!({
                "step": "decision",
                "input": "expire",
                "authority": {"kind": "namespace_grant", "realm_id": "mob.alpha", "namespace": "default"},
                "order_version": 2,
                "at": "2026-11-24T17:18:50Z"
            }),
        );

        let hand_over = WorkOrderDecision {
            input: WorkOrderInputKind::HandOver,
            lapse_cause: None,
            ..lapse
        };
        let mut handed = unattended;
        let object = handed.as_object_mut().expect("decision object");
        object.insert("input".into(), json!("hand_over"));
        object.remove("lapse_cause");
        assert_fixed_json(&hand_over, &handed);
    }

    #[test]
    fn order_event_with_its_transfer_record_round_trips_fixed_json() {
        let event = WorkOrderEvent {
            seq: Some(12),
            realm_id: "mob.alpha".to_string(),
            namespace: WorkNamespace::default(),
            kind: WorkOrderEventKind::Accepted,
            at: at(30),
            order: accepted_transfer(),
            transfer: Some(WorkOrderTransfer {
                item_id: item_id(),
                from_owner: lead(),
                to_owner: reviewer(),
                item_revision_before: 7,
                item_revision_after: 8,
                order_version_before: 1,
                order_version_after: 2,
                authority: WorkAuthorityBasis::HostFence {
                    reference: "declaration/7".to_string(),
                },
            }),
        };
        let fixed = json!({
            "seq": 12,
            "realm_id": "mob.alpha",
            "namespace": "default",
            "kind": "accepted",
            "at": "2026-11-24T17:18:30Z",
            "order": accepted_transfer_json(),
            "transfer": {
                "item_id": "work_0001",
                "from_owner": {"kind": "agent", "id": "mob/alpha/agent/lead"},
                "to_owner": {"kind": "agent", "id": "mob/alpha/agent/reviewer"},
                "item_revision_before": 7,
                "item_revision_after": 8,
                "order_version_before": 1,
                "order_version_after": 2,
                "authority": {"kind": "host_fence", "reference": "declaration/7"}
            }
        });
        assert_fixed_json(&event, &fixed);

        // A ledger entry of a kind this build does not know is refused
        // whole. It is never read as an entry without a kind, and never
        // skipped: a projection rebuilt past it would be silently wrong.
        let mut later_kind = fixed;
        later_kind["kind"] = json!("a_later_kind");
        assert!(serde_json::from_value::<WorkOrderEvent>(later_kind).is_err());
    }

    #[test]
    fn a_receipt_is_rebuilt_from_the_decision_record_alone() {
        let order = accepted_transfer();
        let accept = order
            .receipt(WorkOrderStep::Decision)
            .expect("accept receipt");
        let accept_json = json!({
            "order_id": "order_0001",
            "step": "decision",
            "input": "accept",
            "identity": {"key": "accept-key", "request_digest": "v1:sha256:bb"},
            "order_version": 2,
            "state": "accepted",
            "item": {"item_id": "work_0001", "revision_before": 7, "revision_after": 8},
            "at": "2026-11-24T17:18:30Z"
        });
        assert_fixed_json(&accept, &accept_json);

        // The offer touched no item.
        let offer = order.receipt(WorkOrderStep::Offer).expect("offer receipt");
        assert_fixed_json(
            &offer,
            &json!({
                "order_id": "order_0001",
                "step": "offer",
                "input": "offer",
                "identity": {"key": "offer-key", "request_digest": "v1:sha256:aa"},
                "order_version": 1,
                "state": "offered",
                "at": "2026-11-24T17:18:00Z"
            }),
        );
        assert!(order.receipt(WorkOrderStep::Closure).is_none());

        // The receipt of the acceptance does not change when the order
        // moves on: a replay after the closure is answered with the same
        // value.
        let mut later = order;
        later.version = 3;
        later.state = WorkOrderState::Closed;
        later.updated_at = at(45);
        later.terminal_at = Some(at(45));
        assert_eq!(later.receipt(WorkOrderStep::Decision), Some(accept));

        // A step no party took has no receipt.
        let mut lapsed = accepted_transfer();
        lapsed.decisions.push(WorkOrderDecision {
            step: WorkOrderStep::Closure,
            input: WorkOrderInputKind::Lapse,
            actor: None,
            authority: grant(),
            identity: None,
            order_version: 3,
            item_revision_before: None,
            item_revision_after: None,
            reason: None,
            lapse_cause: Some(WorkOrderLapseCause::ItemEndedOutsideOrder),
            sever_cause: None,
            at: at(50),
        });
        assert!(lapsed.receipt(WorkOrderStep::Closure).is_none());
    }

    #[test]
    fn an_assign_offer_keeps_its_receipt_across_the_acceptance() {
        // Offered: the subject is proposed content and there is no item.
        let offered = offered_child();
        let offer_receipt = offered
            .receipt(WorkOrderStep::Offer)
            .expect("offer receipt");
        assert_eq!(offer_receipt.item, None);
        assert_eq!(offer_receipt.state, WorkOrderState::Offered);

        // Accepted: the commit created the item and the subject is now it.
        let mut accepted = offered;
        accepted.version = 2;
        accepted.state = WorkOrderState::Accepted;
        accepted.subject = WorkOrderSubject::item(item_id(), 2);
        accepted.decisions.push(WorkOrderDecision {
            step: WorkOrderStep::Decision,
            input: WorkOrderInputKind::Accept,
            actor: Some(reviewer_actor().record()),
            authority: grant(),
            identity: Some(admission("accept-key", "v1:sha256:bb")),
            order_version: 2,
            item_revision_before: None,
            item_revision_after: Some(2),
            reason: None,
            lapse_cause: None,
            sever_cause: None,
            at: at(30),
        });
        accepted.updated_at = at(30);

        // A replay of the offer's key is answered with the receipt the
        // offer had, although the order now has an item.
        assert_eq!(accepted.receipt(WorkOrderStep::Offer), Some(offer_receipt));
        // The acceptance created the item: no revision before it.
        let accept_receipt = accepted
            .receipt(WorkOrderStep::Decision)
            .expect("accept receipt");
        assert_fixed_json(
            &accept_receipt.item.expect("item change"),
            &json!({"item_id": "work_0001", "revision_after": 2}),
        );
    }

    #[test]
    fn a_replacement_has_one_receipt_and_the_new_order_owns_it() {
        let older = WorkOrderId::new("order_older").expect("older order");
        let replacing = admission("replace-key", "v1:sha256:dd");

        // The new order: its offer step holds the key and names the order
        // it replaced.
        let mut successor = accepted_transfer();
        successor.supersedes = Some(older.clone());
        successor.decisions[0].identity = Some(replacing.clone());
        let receipt = successor
            .receipt(WorkOrderStep::Offer)
            .expect("the replacement's receipt");
        assert_eq!(receipt.identity, replacing);
        assert_eq!(receipt.supersedes, Some(older.clone()));
        assert_eq!(receipt.order_id, order_id());
        // Only the offer names it.
        assert_eq!(
            successor
                .receipt(WorkOrderStep::Decision)
                .and_then(|receipt| receipt.supersedes),
            None
        );

        // The replaced order: its decision record holds the same key and
        // digest, and it has NO receipt for it. One key, one receipt.
        let mut replaced = accepted_transfer();
        replaced.id = older;
        replaced.version = 2;
        replaced.state = WorkOrderState::Superseded;
        replaced.superseded_by = Some(order_id());
        replaced.decisions.truncate(1);
        replaced.decisions.push(WorkOrderDecision {
            step: WorkOrderStep::Decision,
            input: WorkOrderInputKind::Supersede,
            actor: Some(lead_actor().record()),
            authority: grant(),
            identity: Some(replacing),
            order_version: 2,
            item_revision_before: None,
            item_revision_after: None,
            reason: None,
            lapse_cause: None,
            sever_cause: None,
            at: at(30),
        });
        assert_eq!(
            replaced
                .decision(WorkOrderStep::Decision)
                .map(|decision| decision.input),
            Some(WorkOrderInputKind::Supersede)
        );
        assert_eq!(replaced.receipt(WorkOrderStep::Decision), None);
        // Its own offer keeps its own receipt under its own key.
        assert!(replaced.receipt(WorkOrderStep::Offer).is_some());
    }

    #[test]
    fn the_three_outcomes_round_trip_fixed_json() {
        let receipt = accepted_transfer()
            .receipt(WorkOrderStep::Decision)
            .expect("accept receipt");
        let receipt_json = serde_json::to_value(&receipt).expect("receipt json");

        let committed = WorkOrderOutcome::Committed {
            receipt: receipt.clone(),
        };
        assert_fixed_json(
            &committed,
            &json!({"outcome": "committed", "receipt": receipt_json}),
        );
        let replayed = WorkOrderOutcome::Replayed { receipt };
        assert_fixed_json(
            &replayed,
            &json!({"outcome": "replayed", "receipt": receipt_json}),
        );
        // A replay hands back the first receipt, unchanged.
        assert_eq!(committed.receipt(), replayed.receipt());

        let conflict = WorkOrderOutcome::Conflict {
            input_key: WorkAdmissionKey::new("accept-key").expect("key"),
            order_id: order_id(),
            step: WorkOrderStep::Decision,
        };
        assert_fixed_json(
            &conflict,
            &json!({
                "outcome": "conflict",
                "input_key": "accept-key",
                "order_id": "order_0001",
                "step": "decision"
            }),
        );
        assert!(conflict.receipt().is_none());
    }

    /// The place of each refusal in [`WORK_ORDER_REFUSAL_CODES`]. The match
    /// is exhaustive, so a variant added to the enum does not compile until
    /// it has a place here, and the row below then requires its code in the
    /// list and a sample.
    const fn refusal_index(refusal: &WorkOrderRefusal) -> usize {
        match refusal {
            WorkOrderRefusal::ActorRequired => 0,
            WorkOrderRefusal::NotIntendedAcceptor => 1,
            WorkOrderRefusal::NotOfferer => 2,
            WorkOrderRefusal::NotHolder { .. } => 3,
            WorkOrderRefusal::StaleOrderVersion { .. } => 4,
            WorkOrderRefusal::OrderStateMismatch { .. } => 5,
            WorkOrderRefusal::OfferExpired { .. } => 6,
            WorkOrderRefusal::ItemRevisionMoved { .. } => 7,
            WorkOrderRefusal::OldOwnerMismatch { .. } => 8,
            WorkOrderRefusal::OldOwnerLeaseExpired { .. } => 9,
            WorkOrderRefusal::ItemNotTransferable { .. } => 10,
            WorkOrderRefusal::AcceptorNotSeated => 11,
            WorkOrderRefusal::ParentNotHeld { .. } => 12,
            WorkOrderRefusal::OrderPending { .. } => 13,
            WorkOrderRefusal::OrderHeld { .. } => 14,
            WorkOrderRefusal::OrderCloseRequired { .. } => 15,
            WorkOrderRefusal::EvidenceRequired => 16,
            WorkOrderRefusal::EvidenceUnknown { .. } => 17,
            WorkOrderRefusal::AttentionTargetOccupied => 18,
            WorkOrderRefusal::AuthorityNotLive => 19,
            WorkOrderRefusal::AuthorityFenceUnsupported => 20,
            WorkOrderRefusal::ProtocolUnsupported { .. } => 21,
            WorkOrderRefusal::CustodyStaysLocal => 22,
            WorkOrderRefusal::CounterpartDecides { .. } => 23,
            WorkOrderRefusal::OrderNotFound { .. } => 24,
            WorkOrderRefusal::OperationNotServed { .. } => 25,
            WorkOrderRefusal::AuthorityNotInstalled => 26,
            WorkOrderRefusal::AuthorityNotKnown => 27,
        }
    }

    #[test]
    fn refusal_vocabulary_is_pinned_code_by_code() {
        let refusals: Vec<(WorkOrderRefusal, Value)> = vec![
            (
                WorkOrderRefusal::ActorRequired,
                json!({"code": "actor_required"}),
            ),
            (
                WorkOrderRefusal::NotIntendedAcceptor,
                json!({"code": "not_intended_acceptor"}),
            ),
            (WorkOrderRefusal::NotOfferer, json!({"code": "not_offerer"})),
            (
                WorkOrderRefusal::NotHolder {
                    order_id: order_id(),
                    holder: reviewer_actor().party().clone(),
                },
                json!({
                    "code": "not_holder",
                    "order_id": "order_0001",
                    "holder": reviewer_party_json()
                }),
            ),
            (
                WorkOrderRefusal::StaleOrderVersion {
                    order_id: order_id(),
                    expected: 1,
                    current: 2,
                },
                json!({"code": "stale_order_version", "order_id": "order_0001", "expected": 1, "current": 2}),
            ),
            (
                WorkOrderRefusal::OrderStateMismatch {
                    order_id: order_id(),
                    state: WorkOrderState::Accepted,
                    version: 2,
                    holder: Some(reviewer_actor().party().clone()),
                },
                json!({
                    "code": "order_state_mismatch",
                    "order_id": "order_0001",
                    "state": "accepted",
                    "version": 2,
                    "holder": reviewer_party_json()
                }),
            ),
            (
                WorkOrderRefusal::OfferExpired {
                    order_id: order_id(),
                    expired_at: at(0),
                },
                json!({"code": "offer_expired", "order_id": "order_0001", "expired_at": "2026-11-24T17:18:00Z"}),
            ),
            (
                WorkOrderRefusal::ItemRevisionMoved {
                    item_id: item_id(),
                    pinned: 7,
                    current: 9,
                },
                json!({"code": "item_revision_moved", "item_id": "work_0001", "pinned": 7, "current": 9}),
            ),
            (
                WorkOrderRefusal::OldOwnerMismatch { item_id: item_id() },
                json!({"code": "old_owner_mismatch", "item_id": "work_0001"}),
            ),
            (
                WorkOrderRefusal::OldOwnerLeaseExpired { item_id: item_id() },
                json!({"code": "old_owner_lease_expired", "item_id": "work_0001"}),
            ),
            (
                WorkOrderRefusal::ItemNotTransferable {
                    item_id: item_id(),
                    status: WorkStatus::Blocked,
                },
                json!({"code": "item_not_transferable", "item_id": "work_0001", "status": "blocked"}),
            ),
            (
                WorkOrderRefusal::AcceptorNotSeated,
                json!({"code": "acceptor_not_seated"}),
            ),
            (
                WorkOrderRefusal::ParentNotHeld { item_id: item_id() },
                json!({"code": "parent_not_held", "item_id": "work_0001"}),
            ),
            (
                WorkOrderRefusal::OrderPending {
                    item_id: item_id(),
                    order_id: order_id(),
                },
                json!({"code": "order_pending", "item_id": "work_0001", "order_id": "order_0001"}),
            ),
            (
                WorkOrderRefusal::OrderHeld {
                    item_id: item_id(),
                    order_id: order_id(),
                },
                json!({"code": "order_held", "item_id": "work_0001", "order_id": "order_0001"}),
            ),
            (
                WorkOrderRefusal::OrderCloseRequired {
                    item_id: item_id(),
                    order_id: order_id(),
                },
                json!({"code": "order_close_required", "item_id": "work_0001", "order_id": "order_0001"}),
            ),
            (
                WorkOrderRefusal::EvidenceRequired,
                json!({"code": "evidence_required"}),
            ),
            (
                WorkOrderRefusal::EvidenceUnknown {
                    evidence_id: "ev-9".to_string(),
                },
                json!({"code": "evidence_unknown", "evidence_id": "ev-9"}),
            ),
            (
                WorkOrderRefusal::AttentionTargetOccupied,
                json!({"code": "attention_target_occupied"}),
            ),
            (
                WorkOrderRefusal::AuthorityNotLive,
                json!({"code": "authority_not_live"}),
            ),
            (
                WorkOrderRefusal::AuthorityFenceUnsupported,
                json!({"code": "authority_fence_unsupported"}),
            ),
            (
                WorkOrderRefusal::ProtocolUnsupported {
                    offered: 2,
                    supported: 1,
                },
                json!({"code": "protocol_unsupported", "offered": 2, "supported": 1}),
            ),
            (
                WorkOrderRefusal::CustodyStaysLocal,
                json!({"code": "custody_stays_local"}),
            ),
            (
                WorkOrderRefusal::CounterpartDecides {
                    order_id: order_id(),
                },
                json!({"code": "counterpart_decides", "order_id": "order_0001"}),
            ),
            (
                WorkOrderRefusal::OrderNotFound {
                    order_id: order_id(),
                },
                json!({"code": "order_not_found", "order_id": "order_0001"}),
            ),
            (
                WorkOrderRefusal::OperationNotServed {
                    operation: WorkOrderOperation::OfferAssign,
                },
                json!({"code": "operation_not_served", "operation": "offer_assign"}),
            ),
            (
                WorkOrderRefusal::AuthorityNotInstalled,
                json!({"code": "authority_not_installed"}),
            ),
            (
                WorkOrderRefusal::AuthorityNotKnown,
                json!({"code": "authority_not_known"}),
            ),
        ];

        // One sample per variant, each at the place the exhaustive match
        // gives it, each place holding the variant's code, and no place of
        // the list left without a sample.
        assert_eq!(WORK_ORDER_REFUSAL_CODES.len(), 28);
        assert_eq!(refusals.len(), WORK_ORDER_REFUSAL_CODES.len());
        for (place, (refusal, fixed)) in refusals.iter().enumerate() {
            assert_eq!(refusal_index(refusal), place, "{refusal:?}");
            assert_eq!(WORK_ORDER_REFUSAL_CODES[place], refusal.code());
            assert_fixed_json(refusal, fixed);
            assert_eq!(fixed["code"], json!(refusal.code()));
            assert!(!refusal.to_string().is_empty());
        }
        let unique: BTreeSet<&str> = WORK_ORDER_REFUSAL_CODES.iter().copied().collect();
        assert_eq!(unique.len(), WORK_ORDER_REFUSAL_CODES.len());

        assert!(serde_json::from_value::<WorkOrderRefusal>(json!({"code": "not_a_code"})).is_err());
        // The holder is named only while there is one.
        assert_fixed_json(
            &WorkOrderRefusal::OrderStateMismatch {
                order_id: order_id(),
                state: WorkOrderState::Declined,
                version: 2,
                holder: None,
            },
            &json!({"code": "order_state_mismatch", "order_id": "order_0001", "state": "declined", "version": 2}),
        );
    }

    #[test]
    fn state_kind_step_and_input_vocabularies_are_pinned() {
        fn names<T: Serialize + Copy>(values: &[T], as_str: fn(T) -> &'static str) -> Vec<String> {
            values
                .iter()
                .map(|value| {
                    let wire = serde_json::to_value(value).expect("serialize");
                    assert_eq!(wire, json!(as_str(*value)));
                    as_str(*value).to_string()
                })
                .collect()
        }

        let states = [
            WorkOrderState::Offered,
            WorkOrderState::Accepted,
            WorkOrderState::Declined,
            WorkOrderState::Withdrawn,
            WorkOrderState::Superseded,
            WorkOrderState::Expired,
            WorkOrderState::Closed,
            WorkOrderState::Lapsed,
            WorkOrderState::Severed,
        ];
        assert_eq!(
            names(&states, WorkOrderState::as_str),
            [
                "offered",
                "accepted",
                "declined",
                "withdrawn",
                "superseded",
                "expired",
                "closed",
                "lapsed",
                "severed"
            ]
        );
        let live: Vec<WorkOrderState> = states
            .iter()
            .copied()
            .filter(|state| state.is_live())
            .collect();
        assert_eq!(live, [WorkOrderState::Offered, WorkOrderState::Accepted]);
        assert!(
            states
                .iter()
                .all(|state| state.is_live() != state.is_terminal())
        );

        assert_eq!(
            names(
                &[WorkOrderKind::Transfer, WorkOrderKind::Assign],
                WorkOrderKind::as_str
            ),
            ["transfer", "assign"]
        );
        assert_eq!(
            names(
                &[
                    WorkOrderStep::Offer,
                    WorkOrderStep::Decision,
                    WorkOrderStep::Closure
                ],
                WorkOrderStep::as_str
            ),
            ["offer", "decision", "closure"]
        );
        assert_eq!(
            names(
                &[
                    WorkOrderCloseOutcome::Completed,
                    WorkOrderCloseOutcome::Failed,
                    WorkOrderCloseOutcome::Cancelled,
                    WorkOrderCloseOutcome::HandedOver
                ],
                WorkOrderCloseOutcome::as_str
            ),
            ["completed", "failed", "cancelled", "handed_over"]
        );
        assert_eq!(
            names(
                &[
                    WorkOrderStanding::Current,
                    WorkOrderStanding::OfferExpiredUnobserved,
                    WorkOrderStanding::HolderLapsedUnobserved,
                    WorkOrderStanding::ItemEndedUnobserved,
                    WorkOrderStanding::NotClassified
                ],
                WorkOrderStanding::as_str
            ),
            [
                "current",
                "offer_expired_unobserved",
                "holder_lapsed_unobserved",
                "item_ended_unobserved",
                "not_classified"
            ]
        );
        assert_eq!(
            names(
                &[
                    WorkOrderLapseCause::HolderClaimEnded,
                    WorkOrderLapseCause::ItemEndedOutsideOrder,
                    WorkOrderLapseCause::HolderSeatEnded
                ],
                WorkOrderLapseCause::as_str
            ),
            [
                "holder_claim_ended",
                "item_ended_outside_order",
                "holder_seat_ended"
            ]
        );
        assert_eq!(
            names(
                &[
                    WorkOrderSeverCause::ExchangeWithdrawn,
                    WorkOrderSeverCause::PartySeatEnded,
                    WorkOrderSeverCause::ExchangeProtocolClosed
                ],
                WorkOrderSeverCause::as_str
            ),
            [
                "exchange_withdrawn",
                "party_seat_ended",
                "exchange_protocol_closed"
            ]
        );
        assert_eq!(
            names(
                &[
                    WorkOrderReasonCode::Unspecified,
                    WorkOrderReasonCode::ProtocolUnsupported,
                    WorkOrderReasonCode::OfferExpired
                ],
                WorkOrderReasonCode::as_str
            ),
            ["unspecified", "protocol_unsupported", "offer_expired"]
        );
        // The withdrawal of an exchange is a sever's cause and no reason: a
        // reason that states it does not decode.
        let withdrawn = json!({"code": "exchange_withdrawn"});
        assert!(serde_json::from_value::<WorkOrderReason>(withdrawn).is_err());
        assert_eq!(
            names(
                &[
                    WorkActorSource::MobMember,
                    WorkActorSource::HostPrincipal,
                    WorkActorSource::Counterpart
                ],
                WorkActorSource::as_str
            ),
            ["mob_member", "host_principal", "counterpart"]
        );
        assert_eq!(
            names(
                &[
                    WorkOrderEventKind::Offered,
                    WorkOrderEventKind::Accepted,
                    WorkOrderEventKind::Declined,
                    WorkOrderEventKind::Withdrawn,
                    WorkOrderEventKind::Superseded,
                    WorkOrderEventKind::Expired,
                    WorkOrderEventKind::Closed,
                    WorkOrderEventKind::Lapsed,
                    WorkOrderEventKind::Severed
                ],
                WorkOrderEventKind::as_str
            ),
            [
                "offered",
                "accepted",
                "declined",
                "withdrawn",
                "superseded",
                "expired",
                "closed",
                "lapsed",
                "severed"
            ]
        );

        // Each input: its wire name, the step the input alone decides (none
        // for a sever), the state it leaves.
        let inputs = [
            (
                WorkOrderInputKind::Offer,
                "offer",
                Some(WorkOrderStep::Offer),
                WorkOrderState::Offered,
            ),
            (
                WorkOrderInputKind::Accept,
                "accept",
                Some(WorkOrderStep::Decision),
                WorkOrderState::Accepted,
            ),
            (
                WorkOrderInputKind::Decline,
                "decline",
                Some(WorkOrderStep::Decision),
                WorkOrderState::Declined,
            ),
            (
                WorkOrderInputKind::Withdraw,
                "withdraw",
                Some(WorkOrderStep::Decision),
                WorkOrderState::Withdrawn,
            ),
            (
                WorkOrderInputKind::Supersede,
                "supersede",
                Some(WorkOrderStep::Decision),
                WorkOrderState::Superseded,
            ),
            (
                WorkOrderInputKind::Close,
                "close",
                Some(WorkOrderStep::Closure),
                WorkOrderState::Closed,
            ),
            (
                WorkOrderInputKind::HandOver,
                "hand_over",
                Some(WorkOrderStep::Closure),
                WorkOrderState::Closed,
            ),
            (
                WorkOrderInputKind::Expire,
                "expire",
                Some(WorkOrderStep::Decision),
                WorkOrderState::Expired,
            ),
            (
                WorkOrderInputKind::Lapse,
                "lapse",
                Some(WorkOrderStep::Closure),
                WorkOrderState::Lapsed,
            ),
            (
                WorkOrderInputKind::Sever,
                "sever",
                None,
                WorkOrderState::Severed,
            ),
        ];
        for (input, name, step, state) in inputs {
            assert_eq!(serde_json::to_value(input).expect("serialize"), json!(name));
            assert_eq!(input.as_str(), name);
            assert_eq!(input.step(), step, "{name}");
            assert_eq!(input.resulting_state(), state, "{name}");
            // Only an offer and an acceptance leave the order live.
            assert_eq!(
                state.is_terminal(),
                !matches!(
                    input,
                    WorkOrderInputKind::Offer | WorkOrderInputKind::Accept
                ),
                "{name}"
            );
        }
        // What a request can ask for maps onto four of them.
        assert_eq!(WorkOrderInput::accept().kind(), WorkOrderInputKind::Accept);
        assert_eq!(
            WorkOrderInput::decline(WorkOrderReason::default()).kind(),
            WorkOrderInputKind::Decline
        );
        assert_eq!(
            WorkOrderInput::withdraw().kind(),
            WorkOrderInputKind::Withdraw
        );
        assert_eq!(
            WorkOrderInput::close(WorkOrderCloseOutcome::Failed, Vec::new()).kind(),
            WorkOrderInputKind::Close
        );
    }

    #[test]
    fn a_severed_half_records_its_cause_and_no_party_at_the_step_its_state_names() {
        // A sever of a half that is still offered: the host's act, with no
        // actor and no identity, under the host's own reference.
        let offered = WorkOrderState::Offered;
        let sever = WorkOrderDecision {
            step: WorkOrderStep::Decision,
            input: WorkOrderInputKind::Sever,
            actor: None,
            authority: WorkAuthorityBasis::HostFence {
                reference: "declaration/8".to_string(),
            },
            identity: None,
            order_version: 2,
            item_revision_before: None,
            item_revision_after: None,
            reason: None,
            lapse_cause: None,
            sever_cause: Some(WorkOrderSeverCause::ExchangeWithdrawn),
            at: at(50),
        };
        let fixed = json!({
            "step": "decision",
            "input": "sever",
            "authority": {"kind": "host_fence", "reference": "declaration/8"},
            "order_version": 2,
            "sever_cause": "exchange_withdrawn",
            "at": "2026-11-24T17:18:50Z"
        });
        assert_fixed_json(&sever, &fixed);

        // Each cause has its own name inside a record.
        for (cause, name) in [
            (WorkOrderSeverCause::PartySeatEnded, "party_seat_ended"),
            (
                WorkOrderSeverCause::ExchangeProtocolClosed,
                "exchange_protocol_closed",
            ),
        ] {
            let record = WorkOrderDecision {
                sever_cause: Some(cause),
                ..sever.clone()
            };
            let mut wire = fixed.clone();
            wire["sever_cause"] = json!(name);
            assert_fixed_json(&record, &wire);
        }

        // A cause this build does not know is refused, never dropped.
        let mut later = fixed;
        later["sever_cause"] = json!("a_later_cause");
        assert!(serde_json::from_value::<WorkOrderDecision>(later).is_err());

        // A record written before the cause existed holds none and is
        // written back without the field.
        let offer = offer_decision();
        let wire = serde_json::to_value(&offer).expect("serialize");
        assert!(wire.get("sever_cause").is_none());
        assert_eq!(
            serde_json::from_value::<WorkOrderDecision>(wire).expect("deserialize"),
            offer
        );

        // The record's step is the step its order's state named at the cut,
        // its input leaves the order severed, and the cause it holds is the
        // one that follows from the host's withdrawal request.
        assert_eq!(Some(sever.step), offered.ending_step());
        assert_eq!(sever.input.resulting_state(), WorkOrderState::Severed);
        assert_eq!(
            sever.sever_cause,
            Some(WorkOrderSeverSource::WithdrawalRequest.cause())
        );
    }

    #[test]
    fn a_sever_takes_the_step_its_orders_state_names_and_each_cause_follows_from_its_source() {
        // The input alone does not decide a sever's step.
        assert_eq!(WorkOrderInputKind::Sever.step(), None);
        assert_eq!(
            WorkOrderInputKind::Sever.resulting_state(),
            WorkOrderState::Severed
        );
        // An offered half is cut at the decision step, an accepted one at
        // the closure step; a terminal order has no step left.
        assert_eq!(
            WorkOrderState::Offered.ending_step(),
            Some(WorkOrderStep::Decision)
        );
        assert_eq!(
            WorkOrderState::Accepted.ending_step(),
            Some(WorkOrderStep::Closure)
        );
        for terminal in [
            WorkOrderState::Declined,
            WorkOrderState::Withdrawn,
            WorkOrderState::Superseded,
            WorkOrderState::Expired,
            WorkOrderState::Closed,
            WorkOrderState::Lapsed,
            WorkOrderState::Severed,
        ] {
            assert!(terminal.is_terminal(), "{terminal:?}");
            assert!(!terminal.is_live(), "{terminal:?}");
            assert_eq!(terminal.ending_step(), None, "{terminal:?}");
        }
        // Every other input's own step is the step that ends the state it
        // is taken in.
        for (input, from) in [
            (WorkOrderInputKind::Accept, WorkOrderState::Offered),
            (WorkOrderInputKind::Decline, WorkOrderState::Offered),
            (WorkOrderInputKind::Withdraw, WorkOrderState::Offered),
            (WorkOrderInputKind::Supersede, WorkOrderState::Offered),
            (WorkOrderInputKind::Expire, WorkOrderState::Offered),
            (WorkOrderInputKind::Close, WorkOrderState::Accepted),
            (WorkOrderInputKind::HandOver, WorkOrderState::Accepted),
            (WorkOrderInputKind::Lapse, WorkOrderState::Accepted),
        ] {
            assert_eq!(input.step(), from.ending_step(), "{input:?}");
        }

        // No caller states a cause: each of the three things a sever is
        // committed for has its own, and the three are the whole vocabulary.
        assert_eq!(
            WorkOrderSeverSource::WithdrawalRequest.cause(),
            WorkOrderSeverCause::ExchangeWithdrawn
        );
        assert_eq!(
            WorkOrderSeverSource::VerifiedClosureAnswer.cause(),
            WorkOrderSeverCause::ExchangeProtocolClosed
        );
        assert_eq!(
            WorkOrderSeverSource::ObservedSeatEnd.cause(),
            WorkOrderSeverCause::PartySeatEnded
        );
    }

    #[test]
    fn a_sever_request_names_an_order_and_a_reference_and_states_no_cause() {
        fn replays(
            request: &SeverWorkOrderRequest,
            scope: &WorkOrderScope,
            origin: &WorkOrderSeverOrigin,
            stored: &str,
        ) -> bool {
            request
                .matches_stored_digest(scope, origin, stored)
                .expect("a digest this build reads")
        }

        let reference = |text: &str| WorkOrderSeverReference::new(text).expect("reference");
        let request = SeverWorkOrderRequest::new(order_id(), reference("declaration/8"));
        assert_fixed_json(
            &request,
            &json!({"order_id": "order_0001", "reference": "declaration/8"}),
        );
        let scoped = request
            .clone()
            .with_scope("mob.alpha", WorkNamespace::default());
        assert_fixed_json(
            &scoped,
            &json!({
                "realm_id": "mob.alpha",
                "namespace": "default",
                "order_id": "order_0001",
                "reference": "declaration/8"
            }),
        );

        // The request has no place for a cause, for whose reference it is,
        // for a version or for an actor: none of them decodes.
        for extra in [
            json!({"sever_cause": "exchange_withdrawn"}),
            json!({"cause": "exchange_protocol_closed"}),
            json!({"origin": "host"}),
            json!({"expected_version": 1}),
            json!({"actor": lead_party_json()}),
        ] {
            let mut wire = json!({"order_id": "order_0001", "reference": "declaration/8"});
            for (key, value) in extra.as_object().expect("object") {
                wire[key.as_str()] = value.clone();
            }
            assert!(
                serde_json::from_value::<SeverWorkOrderRequest>(wire).is_err(),
                "{extra}"
            );
        }
        // A reference is canonical text within the bound of every reference.
        for bad in ["", " decl/8", "decl/8 ", "decl\n8"] {
            assert!(WorkOrderSeverReference::new(bad).is_err(), "{bad:?}");
            let wire = json!({"order_id": "order_0001", "reference": bad});
            assert!(serde_json::from_value::<SeverWorkOrderRequest>(wire).is_err());
        }
        let longest = "x".repeat(WORK_ORDER_REF_MAX_BYTES);
        assert!(WorkOrderSeverReference::new(longest).is_ok());
        let too_long = "x".repeat(WORK_ORDER_REF_MAX_BYTES + 1);
        assert!(WorkOrderSeverReference::new(too_long).is_err());

        // Its digest is pinned to fixed bytes, and its identity is its
        // derived key and that digest. The request's own optional scope is
        // not hashed; the resolved scope is.
        let host = WorkOrderSeverOrigin::ThisHost;
        assert_eq!(
            canonical_text_of(&request.digest_body(&scope(), &host)),
            concat!(
                r#"{"content":{"reference":"declaration/8"},"input":"sever","#,
                r#""namespace":"default","order_id":"order_0001","#,
                r#""origin":"host","realm_id":"mob.alpha"}"#
            )
        );
        let digest = request.input_digest(&scope(), &host).expect("digest");
        assert_eq!(digest, GOLDEN_SEVER_DIGEST);
        let scoped_digest = scoped.input_digest(&scope(), &host).expect("digest");
        assert_eq!(scoped_digest, digest);
        let identity = request.input_identity(&scope(), &host).expect("id");
        let key = request.sever_key(&scope(), &host).expect("key");
        assert_eq!(identity.key, key);
        assert_eq!(identity.request_digest, digest);

        // A repeat is a replay; another reference, another order, another
        // scope or another owner of the reference is other content.
        assert!(replays(&request, &scope(), &host, &digest));
        let renamed = SeverWorkOrderRequest::new(order_id(), reference("declaration/9"));
        assert!(!replays(&renamed, &scope(), &host, &digest));
        let second_order = WorkOrderId::new("order_0002").expect("order id");
        let moved = SeverWorkOrderRequest::new(second_order, reference("declaration/8"));
        assert!(!replays(&moved, &scope(), &host, &digest));
        let other_scope = WorkOrderScope::new("mob.beta", WorkNamespace::default());
        assert!(!replays(&request, &other_scope, &host, &digest));
        let carried = WorkOrderSeverOrigin::carried(exchange(), 4);
        assert!(!replays(&request, &scope(), &carried, &digest));
        // A stored digest of a form this build does not know is an error,
        // never "other content".
        assert!(matches!(
            request.matches_stored_digest(&scope(), &host, "v2:sha256:00"),
            Err(WorkOrderError::DigestFormUnknown { .. })
        ));
    }

    #[test]
    fn a_severs_key_is_derived_from_the_half_and_what_it_is_made_under() {
        fn withdrawal(
            order: WorkOrderId,
            text: &str,
            scope: &WorkOrderScope,
            origin: &WorkOrderSeverOrigin,
        ) -> String {
            let reference = WorkOrderSeverReference::new(text).expect("reference");
            SeverWorkOrderRequest::new(order, reference)
                .sever_key(scope, origin)
                .expect("withdrawal key")
                .as_str()
                .to_string()
        }
        fn closed(
            scope: &WorkOrderScope,
            exchange: &WorkExchangeId,
            protocol: u32,
            order: &WorkOrderId,
            version: u64,
        ) -> String {
            closed_protocol_sever_key(scope, exchange, protocol, order, version)
                .expect("closed protocol key")
                .as_str()
                .to_string()
        }

        let second_order = || WorkOrderId::new("order_0002").expect("order id");
        let host = WorkOrderSeverOrigin::ThisHost;
        let carried = WorkOrderSeverOrigin::carried(exchange(), 4);

        // Fixed values, computed outside this crate.
        let own = withdrawal(order_id(), "declaration/8", &scope(), &host);
        assert_eq!(own, GOLDEN_WITHDRAWAL_SEVER_KEY);
        let theirs = withdrawal(order_id(), "declaration/8", &scope(), &carried);
        assert_eq!(theirs, GOLDEN_CARRIED_SEVER_KEY);
        let closure = closed(&scope(), &exchange(), 1, &order_id(), 1);
        assert_eq!(closure, GOLDEN_CLOSED_PROTOCOL_SEVER_KEY);

        // The same content gives the same key: a repeat settles once, and
        // two verified answers to two pushes of one half give one key.
        let own_again = withdrawal(order_id(), "declaration/8", &scope(), &host);
        assert_eq!(own_again, own);
        let closure_again = closed(&scope(), &exchange(), 1, &order_id(), 1);
        assert_eq!(closure_again, closure);

        // Every part of a withdrawal's key is in it. One reference revokes
        // an exchange of many orders: each half has its own key. This
        // host's reference and an equal text of the other host's are two
        // references.
        let other_realm = WorkOrderScope::new("mob.beta", WorkNamespace::default());
        let elsewhere = WorkNamespace::new("other").expect("namespace");
        let other_namespace = WorkOrderScope::new("mob.alpha", elsewhere);
        let later = WorkOrderSeverOrigin::carried(exchange(), 5);
        let other_exchange = WorkExchangeId::new("ops-to-design").expect("exchange id");
        let other_pair = WorkOrderSeverOrigin::carried(other_exchange.clone(), 4);
        let withdrawals = [
            own.clone(),
            theirs.clone(),
            withdrawal(second_order(), "declaration/8", &scope(), &host),
            withdrawal(order_id(), "declaration/9", &scope(), &host),
            withdrawal(order_id(), "declaration/8", &other_realm, &host),
            withdrawal(order_id(), "declaration/8", &other_namespace, &host),
            withdrawal(order_id(), "declaration/8", &scope(), &later),
            withdrawal(order_id(), "declaration/8", &scope(), &other_pair),
        ];
        // Every part of a closed protocol's key is in it.
        let closures = [
            closure.clone(),
            closed(&other_realm, &exchange(), 1, &order_id(), 1),
            closed(&scope(), &other_exchange, 1, &order_id(), 1),
            closed(&scope(), &exchange(), 2, &order_id(), 1),
            closed(&scope(), &exchange(), 1, &second_order(), 1),
            closed(&scope(), &exchange(), 1, &order_id(), 2),
        ];
        // No two severs share a key, and the two derivations never give one
        // key.
        let mut keys = BTreeSet::new();
        for key in withdrawals.iter().chain(closures.iter()) {
            assert!(keys.insert(key.clone()), "{key} twice");
        }
        assert_eq!(keys.len(), 14);

        // A derived key says what it was derived for, is a key the store's
        // admission takes, and has the form only a derivation makes.
        assert!(own.starts_with("order-derived:sever-withdrawal:v1:sha256:"));
        assert!(theirs.starts_with("order-derived:sever-withdrawal:v1:sha256:"));
        assert!(closure.starts_with("order-derived:sever-closed-protocol:v1:sha256:"));
        for key in &keys {
            let derived = WorkAdmissionKey::new(key.clone()).expect("an admission key");
            assert!(is_derived_order_key(&derived), "{key}");
        }

        // No caller may choose a key of that form: a party's request refuses
        // it as its own key, so no party can record first, under a text it
        // worked out, the key a sever will need. Any other key is taken. A
        // key is stored as it is stated: text that would have to be trimmed
        // to become that form is no key at all, and another spelling of the
        // prefix is another key.
        assert!(WorkAdmissionKey::new(format!(" {own}")).is_err());
        let respelled = WorkAdmissionKey::new("Order-Derived:x").expect("an admission key");
        assert!(!is_derived_order_key(&respelled));
        let derived = WorkAdmissionKey::new(own).expect("an admission key");
        let chosen = WorkAdmissionKey::new("offer-key").expect("an admission key");
        assert!(!is_derived_order_key(&chosen));
        let offer = OfferWorkOrderRequest::transfer(reviewer_designation(), item_id(), 7);
        let taken = offer.input_identity(chosen, &scope(), &lead_actor());
        assert!(taken.is_ok());
        let refused = offer.input_identity(derived.clone(), &scope(), &lead_actor());
        assert!(is_invalid_input(refused.map(drop)));
        let accept = WorkOrderInputRequest::new(order_id(), 1, WorkOrderInput::accept());
        let refused = accept.input_identity(derived, &scope(), &reviewer_actor());
        assert!(is_invalid_input(refused.map(drop)));
        assert_eq!(WorkOrderSeverOrigin::ThisHost.canonical(), "host");
        assert_eq!(carried.canonical(), "exchange@4:ops-to-research");
    }

    #[test]
    fn each_protocol_number_has_a_closed_set_of_operations() {
        // Protocol 1, by name and in order. An operation added later is a
        // later protocol number: a change to this list is a change to a
        // number that exists, and this row is what refuses it.
        let protocol_1 = work_order_protocol_operations(1).expect("protocol 1");
        let names: Vec<&str> = protocol_1
            .iter()
            .copied()
            .map(WorkOrderOperation::as_str)
            .collect();
        assert_eq!(
            names,
            [
                "offer_transfer",
                "offer_assign",
                "accept",
                "decline",
                "withdraw",
                "close",
                "sever"
            ]
        );
        assert_eq!(
            work_order_protocol_operations(WORK_ORDER_PROTOCOL),
            Some(protocol_1)
        );
        // A number this build does not know has no set.
        assert_eq!(work_order_protocol_operations(0), None);
        assert_eq!(work_order_protocol_operations(2), None);
        // No operation twice, and each has one wire name.
        let unique: BTreeSet<WorkOrderOperation> = protocol_1.iter().copied().collect();
        assert_eq!(unique.len(), protocol_1.len());
        for operation in protocol_1 {
            assert_fixed_json(operation, &json!(operation.as_str()));
        }
        assert!(serde_json::from_value::<WorkOrderOperation>(json!("expire")).is_err());

        // An operation is an input kind and, for an offer, the order kind.
        let parts: Vec<(WorkOrderInputKind, Option<WorkOrderKind>)> = protocol_1
            .iter()
            .map(|operation| (operation.input_kind(), operation.order_kind()))
            .collect();
        assert_eq!(
            parts,
            [
                (WorkOrderInputKind::Offer, Some(WorkOrderKind::Transfer)),
                (WorkOrderInputKind::Offer, Some(WorkOrderKind::Assign)),
                (WorkOrderInputKind::Accept, None),
                (WorkOrderInputKind::Decline, None),
                (WorkOrderInputKind::Withdraw, None),
                (WorkOrderInputKind::Close, None),
                (WorkOrderInputKind::Sever, None)
            ]
        );
        // What a commit observes is no operation: no request states it.
        for observed in [
            WorkOrderInputKind::Supersede,
            WorkOrderInputKind::HandOver,
            WorkOrderInputKind::Expire,
            WorkOrderInputKind::Lapse,
        ] {
            assert!(
                protocol_1
                    .iter()
                    .all(|operation| operation.input_kind() != observed),
                "{observed:?}"
            );
        }

        // Every request states an operation of the protocol it is made
        // under.
        let transfer = OfferWorkOrderRequest::transfer(reviewer_designation(), item_id(), 7);
        let assign = OfferWorkOrderRequest::assign(
            reviewer_designation(),
            ProposedWorkItem::new("Review the draft"),
        );
        assert_eq!(transfer.operation(), WorkOrderOperation::OfferTransfer);
        assert_eq!(assign.operation(), WorkOrderOperation::OfferAssign);
        let stated = [
            transfer.operation(),
            assign.operation(),
            WorkOrderInput::accept().operation(),
            WorkOrderInput::decline(WorkOrderReason::default()).operation(),
            WorkOrderInput::withdraw().operation(),
            WorkOrderInput::close(WorkOrderCloseOutcome::Failed, Vec::new()).operation(),
            SeverWorkOrderRequest::OPERATION,
        ];
        assert_eq!(stated.as_slice(), protocol_1);
        // A request on an existing order states the operation of its input.
        let accept = WorkOrderInputRequest::new(order_id(), 1, WorkOrderInput::accept());
        assert_eq!(accept.operation(), WorkOrderOperation::Accept);
    }

    #[test]
    fn requests_round_trip_fixed_json_and_refuse_unknown_fields() {
        let offer = OfferWorkOrderRequest::transfer(reviewer_designation(), item_id(), 7)
            .with_terms(WorkOrderTerms::default().with_holder_lease_seconds(3600));
        let offer_json = json!({
            "kind": "transfer",
            "acceptor": reviewer_designation_json(),
            "subject": {"item": {"item_id": "work_0001", "item_revision": 7}},
            "terms": {"holder_lease_seconds": 3600},
            "protocol": 1
        });
        assert_fixed_json(&offer, &offer_json);

        // The protocol defaults to the current one when a caller omits it.
        let mut without_protocol = offer_json.clone();
        without_protocol
            .as_object_mut()
            .expect("offer object")
            .remove("protocol");
        assert_eq!(
            serde_json::from_value::<OfferWorkOrderRequest>(without_protocol).expect("offer"),
            offer
        );

        let assign = OfferWorkOrderRequest::assign(
            reviewer_designation(),
            ProposedWorkItem::new("Review the notes").with_description("Second pass"),
        )
        .with_parent(
            WorkOrderParent::new(WorkItemId::new("work_0000").expect("parent item"))
                .with_order(WorkOrderId::new("order_0000").expect("parent order")),
        )
        .with_scope("mob.alpha", WorkNamespace::default());
        assert_fixed_json(
            &assign,
            &json!({
                "realm_id": "mob.alpha",
                "namespace": "default",
                "kind": "assign",
                "acceptor": reviewer_designation_json(),
                "subject": {"proposed": {"title": "Review the notes", "description": "Second pass"}},
                "parent": {"item_id": "work_0000", "order_id": "order_0000"},
                "protocol": 1
            }),
        );

        let close = WorkOrderInputRequest::new(
            order_id(),
            2,
            WorkOrderInput::close(
                WorkOrderCloseOutcome::Completed,
                vec![WorkOrderEvidenceRef::item("ev-1")],
            ),
        );
        assert_fixed_json(
            &close,
            &json!({
                "order_id": "order_0001",
                "expected_version": 2,
                "input": {
                    "kind": "close",
                    "outcome": "completed",
                    "evidence": [{"kind": "item", "evidence_id": "ev-1"}]
                }
            }),
        );
        assert_fixed_json(
            &WorkOrderInputRequest::new(order_id(), 1, WorkOrderInput::accept()),
            &json!({"order_id": "order_0001", "expected_version": 1, "input": {"kind": "accept"}}),
        );
        assert_fixed_json(
            &WorkOrderInputRequest::new(
                order_id(),
                1,
                WorkOrderInput::withdraw_because(
                    WorkOrderReason::new(WorkOrderReasonCode::Unspecified)
                        .with_note("the offer was made in error"),
                ),
            ),
            &json!({
                "order_id": "order_0001",
                "expected_version": 1,
                "input": {
                    "kind": "withdraw",
                    "reason": {"code": "unspecified", "note": "the offer was made in error"}
                }
            }),
        );
        // No party states the withdrawal of an exchange: a request whose
        // reason names it does not decode.
        let stating_it = json!({
            "order_id": "order_0001",
            "expected_version": 1,
            "input": {"kind": "withdraw", "reason": {"code": "exchange_withdrawn"}}
        });
        assert!(serde_json::from_value::<WorkOrderInputRequest>(stating_it).is_err());

        // A caller cannot smuggle in what the commit assigns or the host
        // binds: every such name is an unknown field and the request is
        // refused whole, at the top of a request and inside each part.
        for smuggled in ["offerer", "actor", "id", "state", "version", "authority"] {
            let mut with_field = offer_json.clone();
            with_field
                .as_object_mut()
                .expect("offer object")
                .insert(smuggled.to_string(), json!("x"));
            assert!(
                serde_json::from_value::<OfferWorkOrderRequest>(with_field).is_err(),
                "offer accepted `{smuggled}`"
            );
            assert!(
                serde_json::from_value::<WorkOrderInputRequest>(json!({
                    "order_id": "order_0001",
                    "expected_version": 1,
                    "input": {"kind": "accept"},
                    smuggled: "x"
                }))
                .is_err(),
                "input request accepted `{smuggled}`"
            );
            // Inside the input itself, an acceptance included: it has no
            // fields, and takes none.
            for input in [
                json!({"kind": "accept"}),
                json!({"kind": "decline", "reason": {}}),
                json!({"kind": "withdraw"}),
                json!({"kind": "close", "outcome": "failed"}),
            ] {
                let mut with_field = input.clone();
                with_field
                    .as_object_mut()
                    .expect("input object")
                    .insert(smuggled.to_string(), json!("x"));
                assert!(
                    serde_json::from_value::<WorkOrderInput>(input).is_ok(),
                    "the plain input must decode"
                );
                assert!(
                    serde_json::from_value::<WorkOrderInput>(with_field.clone()).is_err(),
                    "input {with_field} accepted `{smuggled}`"
                );
            }
            // Inside the subject, the terms, a reason and an evidence
            // reference.
            for (part, value) in [
                (
                    "subject",
                    json!({"item": {"item_id": "work_0001", "item_revision": 7, smuggled: "x"}}),
                ),
                (
                    "terms",
                    json!({"holder_lease_seconds": 3600, smuggled: "x"}),
                ),
            ] {
                let mut with_field = offer_json.clone();
                with_field
                    .as_object_mut()
                    .expect("offer object")
                    .insert(part.to_string(), value);
                assert!(
                    serde_json::from_value::<OfferWorkOrderRequest>(with_field).is_err(),
                    "offer accepted `{smuggled}` inside its {part}"
                );
            }
            assert!(
                serde_json::from_value::<WorkOrderReason>(
                    json!({"code": "unspecified", smuggled: "x"})
                )
                .is_err()
            );
            assert!(
                serde_json::from_value::<WorkOrderEvidenceRef>(
                    json!({"kind": "item", "evidence_id": "ev-1", smuggled: "x"})
                )
                .is_err()
            );
        }
        // A hand-over cannot even be spelled as an input.
        assert!(
            serde_json::from_value::<WorkOrderInputRequest>(json!({
                "order_id": "order_0001",
                "expected_version": 1,
                "input": {"kind": "hand_over"}
            }))
            .is_err()
        );
    }

    #[test]
    fn filter_round_trips_fixed_json() {
        assert_fixed_json(&WorkOrderFilter::default(), &json!({}));
        // "Pending for me": the bound actor's own part. The filter holds no
        // party; the service takes it from the actor, seat included.
        let pending_for_me = WorkOrderFilter {
            mine: Some(WorkOrderRole::Acceptor),
            states: BTreeSet::from([WorkOrderState::Offered]),
            limit: Some(20),
            ..WorkOrderFilter::default()
        };
        assert_fixed_json(
            &pending_for_me,
            &json!({"mine": "acceptor", "states": ["offered"], "limit": 20}),
        );
        // Another party is named as a request names it: by designation.
        let offered_by_lead = WorkOrderFilter {
            offerer: Some(WorkOrderDesignation::local(lead())),
            acceptor: Some(reviewer_designation()),
            ..WorkOrderFilter::default()
        };
        assert_fixed_json(
            &offered_by_lead,
            &json!({
                "acceptor": reviewer_designation_json(),
                "offerer": {"kind": "local", "key": {"kind": "agent", "id": "mob/alpha/agent/lead"}}
            }),
        );
        // No read shape holds a seat or a generation: a pinned party in the
        // place of a designation is refused whole.
        assert!(
            serde_json::from_value::<WorkOrderFilter>(json!({"acceptor": reviewer_party_json()}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<WorkOrderFilter>(json!({"offerer": {
                "kind": "counterpart",
                "exchange": "ops-to-research",
                "generation": 4,
                "party_ref": "ops"
            }}))
            .is_err()
        );
        for (role, name) in [
            (WorkOrderRole::Acceptor, "acceptor"),
            (WorkOrderRole::Offerer, "offerer"),
            (WorkOrderRole::Holder, "holder"),
        ] {
            assert_eq!(role.as_str(), name);
            assert_eq!(serde_json::to_value(role).expect("serialize"), json!(name));
        }
        let children_and_halves = WorkOrderFilter {
            parent_item_id: Some(WorkItemId::new("work_0000").expect("parent item")),
            exchange: Some(exchange()),
            counterpart_order: Some(
                WorkCounterpartOrderRef::new("order_remote_9").expect("counterpart order"),
            ),
            ..WorkOrderFilter::default()
        };
        assert_fixed_json(
            &children_and_halves,
            &json!({
                "parent_item_id": "work_0000",
                "exchange": "ops-to-research",
                "counterpart_order": "order_remote_9"
            }),
        );
        assert!(serde_json::from_value::<WorkOrderFilter>(json!({"owner": "x"})).is_err());
    }

    fn refusal_of(result: Result<(), WorkOrderError>) -> WorkOrderRefusal {
        match result {
            Err(WorkOrderError::Refused(refusal)) => refusal,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn is_invalid_input(result: Result<(), WorkOrderError>) -> bool {
        matches!(
            result,
            Err(WorkOrderError::Graph(WorkGraphError::InvalidInput(_)))
        )
    }

    #[test]
    fn offer_validation_binds_the_kind_to_its_subject_and_keeps_custody_local() {
        let transfer = OfferWorkOrderRequest::transfer(reviewer_designation(), item_id(), 7);
        assert!(transfer.validate().is_ok());
        let assign =
            OfferWorkOrderRequest::assign(reviewer_designation(), ProposedWorkItem::new("Review"));
        assert!(assign.validate().is_ok());
        let parent = WorkOrderParent::new(WorkItemId::new("work_0000").expect("parent item"));
        assert!(
            assign
                .clone()
                .with_parent(parent.clone())
                .validate()
                .is_ok()
        );

        // Only an assign offer delegates a child.
        assert!(is_invalid_input(
            transfer.clone().with_parent(parent).validate()
        ));
        let mut transfer_of_proposed = assign;
        transfer_of_proposed.kind = WorkOrderKind::Transfer;
        assert!(is_invalid_input(transfer_of_proposed.validate()));
        let mut assign_of_existing = transfer.clone();
        assign_of_existing.kind = WorkOrderKind::Assign;
        assert!(is_invalid_input(assign_of_existing.validate()));

        let other_side = WorkOrderDesignation::counterpart(
            exchange(),
            WorkCounterpartPartyRef::new("intake").expect("party ref"),
        );
        assert_eq!(
            refusal_of(
                OfferWorkOrderRequest::transfer(other_side.clone(), item_id(), 7).validate()
            ),
            WorkOrderRefusal::CustodyStaysLocal
        );
        // Work may be assigned across an exchange; only custody may not cross.
        assert!(
            OfferWorkOrderRequest::assign(other_side, ProposedWorkItem::new("Review"))
                .validate()
                .is_ok()
        );

        // Only the counterpart's own offer names the other side's order.
        let inbound = golden_inbound();
        assert!(inbound.validate_for(&counterpart_actor()).is_ok());
        assert!(is_invalid_input(inbound.validate_for(&lead_actor())));
        // And a request that is refused for its shape has no digest.
        assert!(inbound.input_digest(&scope(), &lead_actor()).is_err());
        assert!(
            inbound
                .input_identity(
                    WorkAdmissionKey::new("k").expect("key"),
                    &scope(),
                    &lead_actor()
                )
                .is_err()
        );

        let mut newer_protocol = transfer.clone();
        newer_protocol.protocol = WORK_ORDER_PROTOCOL + 1;
        assert_eq!(
            refusal_of(newer_protocol.validate()),
            WorkOrderRefusal::ProtocolUnsupported {
                offered: WORK_ORDER_PROTOCOL + 1,
                supported: WORK_ORDER_PROTOCOL,
            }
        );

        for seconds in [0, MAX_WORK_CLAIM_LEASE_SECONDS + 1] {
            assert!(is_invalid_input(
                transfer
                    .clone()
                    .with_terms(WorkOrderTerms::default().with_holder_lease_seconds(seconds))
                    .validate()
            ));
        }
        assert!(
            transfer
                .with_terms(
                    WorkOrderTerms::default()
                        .with_holder_lease_seconds(MAX_WORK_CLAIM_LEASE_SECONDS)
                )
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn free_text_and_times_have_one_spelling_and_a_bound() {
        let transfer = OfferWorkOrderRequest::transfer(reviewer_designation(), item_id(), 7);
        let with_note = |note: String| {
            transfer
                .clone()
                .with_terms(WorkOrderTerms::default().with_note(note))
                .validate()
        };
        // A note that is present is not empty: an empty one and an absent
        // one would have one meaning and two digests.
        assert!(is_invalid_input(with_note(String::new())));
        assert!(with_note("n".repeat(WORK_ORDER_NOTE_MAX_BYTES)).is_ok());
        assert!(is_invalid_input(with_note(
            "n".repeat(WORK_ORDER_NOTE_MAX_BYTES + 1)
        )));

        // An expiry is a whole number of milliseconds, which is what the
        // digest hashes: two offers that differ below that never share one.
        let whole = Utc
            .with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
            .single()
            .expect("fixed expiry");
        let with_expiry = |at: DateTime<Utc>| {
            transfer
                .clone()
                .with_terms(WorkOrderTerms::default().with_offer_expires_at(at))
                .validate()
        };
        assert!(with_expiry(whole).is_ok());
        assert!(with_expiry(whole + chrono::Duration::milliseconds(250)).is_ok());
        assert!(is_invalid_input(with_expiry(
            whole + chrono::Duration::microseconds(250)
        )));
        assert!(is_invalid_input(with_expiry(
            whole + chrono::Duration::nanoseconds(1)
        )));
        // A time written as second 60 reads as the same instant as the
        // second after it and keeps another text: refused, so the two never
        // share a digest.
        let second_sixty = (whole - chrono::Duration::seconds(1))
            .with_nanosecond(1_000_000_000)
            .expect("a leap second");
        assert_eq!(second_sixty.timestamp_millis(), whole.timestamp_millis());
        assert_ne!(second_sixty, whole);
        assert!(is_invalid_input(with_expiry(second_sixty)));

        // A proposed item: a title that says something, within a bound; a
        // description that is absent or says something, within a bound.
        let assign = |item: ProposedWorkItem| {
            OfferWorkOrderRequest::assign(reviewer_designation(), item).validate()
        };
        assert!(is_invalid_input(assign(ProposedWorkItem::new("  "))));
        assert!(
            assign(ProposedWorkItem::new(
                "t".repeat(WORK_ORDER_TITLE_MAX_BYTES)
            ))
            .is_ok()
        );
        assert!(is_invalid_input(assign(ProposedWorkItem::new(
            "t".repeat(WORK_ORDER_TITLE_MAX_BYTES + 1)
        ))));
        assert!(is_invalid_input(assign(
            ProposedWorkItem::new("Review").with_description("")
        )));
        assert!(is_invalid_input(assign(
            ProposedWorkItem::new("Review")
                .with_description("d".repeat(WORK_ORDER_DESCRIPTION_MAX_BYTES + 1))
        )));

        // A reason's note follows the same rule.
        let decline = |reason: WorkOrderReason| {
            WorkOrderInputRequest::new(order_id(), 1, WorkOrderInput::decline(reason)).validate()
        };
        assert!(decline(WorkOrderReason::default()).is_ok());
        assert!(is_invalid_input(decline(
            WorkOrderReason::default().with_note("")
        )));
        assert!(is_invalid_input(decline(
            WorkOrderReason::default().with_note("n".repeat(WORK_ORDER_NOTE_MAX_BYTES + 1))
        )));
    }

    #[test]
    fn closure_validation_binds_completion_to_evidence() {
        let close = |outcome, evidence: Vec<WorkOrderEvidenceRef>| {
            WorkOrderInputRequest::new(order_id(), 2, WorkOrderInput::close(outcome, evidence))
        };
        let evidence = || vec![WorkOrderEvidenceRef::item("ev-1")];

        assert_eq!(
            refusal_of(close(WorkOrderCloseOutcome::Completed, Vec::new()).validate()),
            WorkOrderRefusal::EvidenceRequired
        );
        assert!(
            close(WorkOrderCloseOutcome::Completed, evidence())
                .validate()
                .is_ok()
        );
        // An unsuccessful closure needs none.
        assert!(
            close(WorkOrderCloseOutcome::Failed, Vec::new())
                .validate()
                .is_ok()
        );
        assert!(
            close(WorkOrderCloseOutcome::Cancelled, Vec::new())
                .validate()
                .is_ok()
        );
        // A hand-over is recorded by a successor's acceptance, never asked for.
        assert!(is_invalid_input(
            close(WorkOrderCloseOutcome::HandedOver, evidence()).validate()
        ));
        // An evidence reference says something, within a bound.
        for bad in [
            WorkOrderEvidenceRef::item(" "),
            WorkOrderEvidenceRef::item("e".repeat(WORK_ORDER_EVIDENCE_TEXT_MAX_BYTES + 1)),
            WorkOrderEvidenceRef::counterpart_digest("", "sha256:cc"),
            WorkOrderEvidenceRef::counterpart_digest("report", ""),
        ] {
            assert!(
                is_invalid_input(
                    close(WorkOrderCloseOutcome::Completed, vec![bad.clone()]).validate()
                ),
                "accepted {bad:?}"
            );
        }
    }

    #[test]
    fn the_form_of_closure_evidence_follows_who_closes() {
        let by_id = WorkOrderInputRequest::new(
            order_id(),
            2,
            WorkOrderInput::close(
                WorkOrderCloseOutcome::Completed,
                vec![WorkOrderEvidenceRef::item("ev-1")],
            ),
        );
        let by_digest = WorkOrderInputRequest::new(
            order_id(),
            2,
            WorkOrderInput::close(
                WorkOrderCloseOutcome::Completed,
                vec![WorkOrderEvidenceRef::counterpart_digest(
                    "report",
                    "sha256:cc",
                )],
            ),
        );

        // A holder of this graph names evidence on the item. A digest it
        // typed is evidence of nothing here.
        assert!(by_id.validate_for(&reviewer_actor()).is_ok());
        assert_eq!(
            refusal_of(by_digest.validate_for(&reviewer_actor())),
            WorkOrderRefusal::EvidenceUnknown {
                evidence_id: "sha256:cc".to_string(),
            }
        );
        // A counterpart's mirrored closure carries digests. An id of the
        // other graph names nothing here.
        assert!(by_digest.validate_for(&counterpart_actor()).is_ok());
        assert_eq!(
            refusal_of(by_id.validate_for(&counterpart_actor())),
            WorkOrderRefusal::EvidenceUnknown {
                evidence_id: "ev-1".to_string(),
            }
        );
        // The shape rules still come first, whoever asks.
        let empty = WorkOrderInputRequest::new(
            order_id(),
            2,
            WorkOrderInput::close(WorkOrderCloseOutcome::Completed, Vec::new()),
        );
        assert_eq!(
            refusal_of(empty.validate_for(&counterpart_actor())),
            WorkOrderRefusal::EvidenceRequired
        );
        // Other inputs have nothing that depends on the actor.
        assert!(
            WorkOrderInputRequest::new(order_id(), 1, WorkOrderInput::accept())
                .validate_for(&counterpart_actor())
                .is_ok()
        );
    }

    /// The offer every digest row below starts from.
    fn golden_offer() -> OfferWorkOrderRequest {
        OfferWorkOrderRequest::transfer(reviewer_designation(), item_id(), 7).with_terms(
            WorkOrderTerms::default()
                .with_offer_expires_at(
                    Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
                        .single()
                        .expect("fixed expiry"),
                )
                .with_holder_lease_seconds(3600)
                .with_note("handover of the release notes"),
        )
    }

    /// A delegated child across an exchange: every optional part present.
    fn golden_assign() -> OfferWorkOrderRequest {
        OfferWorkOrderRequest::assign(
            WorkOrderDesignation::counterpart(
                exchange(),
                WorkCounterpartPartyRef::new("intake").expect("party ref"),
            ),
            ProposedWorkItem::new("Review the notes").with_description("Second pass"),
        )
        .with_parent(
            WorkOrderParent::new(WorkItemId::new("work_0000").expect("parent item"))
                .with_order(WorkOrderId::new("order_0000").expect("parent order")),
        )
        .with_supersedes(WorkOrderId::new("order_older").expect("older order"))
    }

    /// The receiving half of the other side's order: offered by the
    /// counterpart actor, which alone may name the other side's order.
    fn golden_inbound() -> OfferWorkOrderRequest {
        OfferWorkOrderRequest::assign(
            reviewer_designation(),
            ProposedWorkItem::new("Review the notes"),
        )
        .with_counterpart_order(
            WorkCounterpartOrderRef::new("order_remote_9").expect("counterpart order"),
        )
    }

    fn canonical_text_of(body: &Value) -> String {
        String::from_utf8(canonical_input_bytes(body).expect("canonical bytes")).expect("utf-8")
    }

    // The eight fixed digests below were computed outside this crate, by
    // SHA-256 over the domain string, one zero byte and the canonical text
    // written out in each row. A change to what is hashed, to the order of
    // the keys or to the escaping fails these rows. Once the order surface
    // is released they must never be updated to follow such a change: a
    // change of what is hashed is a new form with a new name, and the form
    // named here keeps these values.

    const GOLDEN_OFFER_DIGEST: &str =
        "v1:sha256:79837652526f82e70314a90e57e34f2c4e8dceed5fc68981d1dcbe582bfbed15";
    const GOLDEN_ASSIGN_DIGEST: &str =
        "v1:sha256:fb553fecf9fa9471a7b0c13e6d938cc6e6664895b3868dbe708579802995eabb";
    const GOLDEN_INBOUND_DIGEST: &str =
        "v1:sha256:fff87600e21adf913b487b72ce28a7795665a4fd625d9e980261330ccbfc31da";
    const GOLDEN_ACCEPT_DIGEST: &str =
        "v1:sha256:d19f131146e53ac4ea0b7e5d1e04af613165d4ab6757fb8745c644f7233544f7";
    const GOLDEN_DECLINE_DIGEST: &str =
        "v1:sha256:db832877c61f423cbb2d47410df2f88a918a59d107308f0a656bf705ec8e176f";
    const GOLDEN_CLOSE_DIGEST: &str =
        "v1:sha256:0d64771d0cf42111933d513d7bfa2753332f71760d03ba4f32f89a55a2c793e7";
    const GOLDEN_MIRRORED_CLOSE_DIGEST: &str =
        "v1:sha256:46586689dfe7bc1f7e696a589a328a3baa27d38bdb38ea3db5d946d5fd902ed1";
    const GOLDEN_ESCAPES_DIGEST: &str =
        "v1:sha256:542fc6f5709f08ebc9bd6ff904b1bdd7961969e6a4c85c736cec921f0eace6ae";

    // The four fixed values below belong to the host's sever: the digest
    // of its request and three derived keys. They were computed outside
    // this crate in the same way, each over its own domain string, and
    // the same rule holds for them.

    const GOLDEN_SEVER_DIGEST: &str =
        "v1:sha256:22c4d1969c56b9b5ad8b9fdf2b4d7eb2fee6f25c97b602b4ed74d6bdb85ded2e";
    const GOLDEN_WITHDRAWAL_SEVER_KEY: &str = "order-derived:sever-withdrawal:v1:sha256:9e63e4bbe88bd0347fadbb8168637cded202df1dc7b8c1d7f4d2399278d897ce";
    const GOLDEN_CARRIED_SEVER_KEY: &str = "order-derived:sever-withdrawal:v1:sha256:c5fbbb5d0c8e1b3e64e3dfebafd8188245f3e3c38ab102d8b4eecfbbd962c488";
    const GOLDEN_CLOSED_PROTOCOL_SEVER_KEY: &str = "order-derived:sever-closed-protocol:v1:sha256:8946eca26afd9ab89c92b4b20923dd12986e96a0c83d26483be56d5a31770962";

    #[test]
    fn offer_input_digests_are_pinned_to_fixed_bytes() {
        let offer = golden_offer();
        assert_eq!(
            canonical_text_of(&offer.digest_body(&scope(), &lead_actor())),
            concat!(
                r#"{"actor":"local@0190a7c8-1111-4222-8333-444455556666.3:agent:mob/alpha/agent/lead","#,
                r#""content":{"acceptor":"local:agent:mob/alpha/agent/reviewer","#,
                r#""kind":"transfer","protocol":1,"#,
                r#""subject":{"item":{"item_id":"work_0001","item_revision":7}},"#,
                r#""terms":{"holder_lease_seconds":3600,"#,
                r#""note":"handover of the release notes","#,
                r#""offer_expires_at_ms":1796083200000}},"#,
                r#""input":"offer","namespace":"default","realm_id":"mob.alpha"}"#
            )
        );
        assert_eq!(
            offer
                .input_digest(&scope(), &lead_actor())
                .expect("offer digest"),
            GOLDEN_OFFER_DIGEST
        );
        // The digest says which form made it.
        assert!(
            GOLDEN_OFFER_DIGEST.starts_with(&format!("{WORK_ORDER_INPUT_DIGEST_FORM}:sha256:"))
        );
        let identity = offer
            .input_identity(
                WorkAdmissionKey::new("offer-key").expect("key"),
                &scope(),
                &lead_actor(),
            )
            .expect("offer identity");
        assert_eq!(identity.key.as_str(), "offer-key");
        assert_eq!(identity.request_digest, GOLDEN_OFFER_DIGEST);

        let assign = golden_assign();
        assert_eq!(
            canonical_text_of(&assign.digest_body(&scope(), &lead_actor())),
            concat!(
                r#"{"actor":"local@0190a7c8-1111-4222-8333-444455556666.3:agent:mob/alpha/agent/lead","#,
                r#""content":{"acceptor":"counterpart:ops-to-research:intake","#,
                r#""kind":"assign","#,
                r#""parent":{"item_id":"work_0000","order_id":"order_0000"},"protocol":1,"#,
                r#""subject":{"proposed":{"description":"Second pass","title":"Review the notes"}},"#,
                r#""supersedes":"order_older","terms":{}},"#,
                r#""input":"offer","namespace":"default","realm_id":"mob.alpha"}"#
            )
        );
        assert_eq!(
            assign
                .input_digest(&scope(), &lead_actor())
                .expect("assign digest"),
            GOLDEN_ASSIGN_DIGEST
        );

        let inbound = golden_inbound();
        assert_eq!(
            canonical_text_of(&inbound.digest_body(&scope(), &counterpart_actor())),
            concat!(
                r#"{"actor":"counterpart@4:ops-to-research:ops","#,
                r#""content":{"acceptor":"local:agent:mob/alpha/agent/reviewer","#,
                r#""counterpart_order":"order_remote_9","kind":"assign","protocol":1,"#,
                r#""subject":{"proposed":{"title":"Review the notes"}},"terms":{}},"#,
                r#""input":"offer","namespace":"default","realm_id":"mob.alpha"}"#
            )
        );
        assert_eq!(
            inbound
                .input_digest(&scope(), &counterpart_actor())
                .expect("inbound digest"),
            GOLDEN_INBOUND_DIGEST
        );
    }

    #[test]
    fn accept_decline_and_close_input_digests_are_pinned_to_fixed_bytes() {
        let accept = WorkOrderInputRequest::new(order_id(), 1, WorkOrderInput::accept());
        assert_eq!(
            canonical_text_of(&accept.digest_body(&scope(), &reviewer_actor())),
            concat!(
                r#"{"actor":"local@0190a7c8-1111-4222-8333-444455556666.1:agent:mob/alpha/agent/reviewer","#,
                r#""content":{},"#,
                r#""expected_version":1,"input":"accept","namespace":"default","#,
                r#""order_id":"order_0001","realm_id":"mob.alpha"}"#
            )
        );
        assert_eq!(
            accept
                .input_digest(&scope(), &reviewer_actor())
                .expect("accept digest"),
            GOLDEN_ACCEPT_DIGEST
        );

        // Non-ASCII text is written as is; a quote and a line break are
        // escaped as JSON requires.
        let decline = WorkOrderInputRequest::new(
            order_id(),
            1,
            WorkOrderInput::decline(
                WorkOrderReason::new(WorkOrderReasonCode::ProtocolUnsupported)
                    .with_note("caf\u{e9} \"quoted\"\nline"),
            ),
        );
        assert_eq!(
            canonical_text_of(&decline.digest_body(&scope(), &reviewer_actor())),
            concat!(
                r#"{"actor":"local@0190a7c8-1111-4222-8333-444455556666.1:agent:mob/alpha/agent/reviewer","#,
                r#""content":{"reason":{"code":"protocol_unsupported","#,
                "\"note\":\"caf\u{e9} \\\"quoted\\\"\\nline\"}},",
                r#""expected_version":1,"input":"decline","namespace":"default","#,
                r#""order_id":"order_0001","realm_id":"mob.alpha"}"#
            )
        );
        assert_eq!(
            decline
                .input_digest(&scope(), &reviewer_actor())
                .expect("decline digest"),
            GOLDEN_DECLINE_DIGEST
        );

        let close = WorkOrderInputRequest::new(
            order_id(),
            2,
            WorkOrderInput::close(
                WorkOrderCloseOutcome::Completed,
                vec![
                    WorkOrderEvidenceRef::item("ev-1"),
                    WorkOrderEvidenceRef::item("ev-2"),
                ],
            ),
        );
        assert_eq!(
            canonical_text_of(&close.digest_body(&scope(), &reviewer_actor())),
            concat!(
                r#"{"actor":"local@0190a7c8-1111-4222-8333-444455556666.1:agent:mob/alpha/agent/reviewer","#,
                r#""content":{"evidence":[{"evidence_id":"ev-1","kind":"item"},"#,
                r#"{"evidence_id":"ev-2","kind":"item"}],"#,
                r#""outcome":"completed"},"#,
                r#""expected_version":2,"input":"close","namespace":"default","#,
                r#""order_id":"order_0001","realm_id":"mob.alpha"}"#
            )
        );
        assert_eq!(
            close
                .input_digest(&scope(), &reviewer_actor())
                .expect("close digest"),
            GOLDEN_CLOSE_DIGEST
        );

        let mirrored = WorkOrderInputRequest::new(
            order_id(),
            2,
            WorkOrderInput::close(
                WorkOrderCloseOutcome::Completed,
                vec![WorkOrderEvidenceRef::counterpart_digest(
                    "report",
                    "sha256:cc",
                )],
            ),
        );
        assert_eq!(
            canonical_text_of(&mirrored.digest_body(&scope(), &counterpart_actor())),
            concat!(
                r#"{"actor":"counterpart@4:ops-to-research:ops","#,
                r#""content":{"evidence":["#,
                r#"{"digest":"sha256:cc","evidence_kind":"report","kind":"counterpart_digest"}],"#,
                r#""outcome":"completed"},"#,
                r#""expected_version":2,"input":"close","namespace":"default","#,
                r#""order_id":"order_0001","realm_id":"mob.alpha"}"#
            )
        );
        assert_eq!(
            mirrored
                .input_digest(&scope(), &counterpart_actor())
                .expect("mirrored close digest"),
            GOLDEN_MIRRORED_CLOSE_DIGEST
        );
    }

    #[test]
    fn every_class_of_string_escape_is_pinned_to_fixed_bytes() {
        // One note that holds each class the canonical form treats in its
        // own way: a backslash; a tab; a control character with no short
        // form; U+007F; the two line separators that some writers escape;
        // a character outside the basic plane; a quote; a line feed; a
        // carriage return; a backspace; a form feed.
        let note = "a\\b\tc\u{1}d\u{7f}e\u{2028}f\u{2029}g\u{1F600}h\"i\nj\rk\u{8}l\u{c}m";
        let decline = WorkOrderInputRequest::new(
            order_id(),
            1,
            WorkOrderInput::decline(WorkOrderReason::default().with_note(note)),
        );
        assert_eq!(
            canonical_text_of(&decline.digest_body(&scope(), &reviewer_actor())),
            concat!(
                r#"{"actor":"local@0190a7c8-1111-4222-8333-444455556666.1:agent:mob/alpha/agent/reviewer","#,
                r#""content":{"reason":{"code":"unspecified","#,
                "\"note\":\"a\\\\b\\tc\\u0001d\u{7f}e\u{2028}f\u{2029}g\u{1F600}h\\\"i\\nj\\rk\\bl\\fm\"}},",
                r#""expected_version":1,"input":"decline","namespace":"default","#,
                r#""order_id":"order_0001","realm_id":"mob.alpha"}"#
            )
        );
        assert_eq!(
            decline
                .input_digest(&scope(), &reviewer_actor())
                .expect("escapes digest"),
            GOLDEN_ESCAPES_DIGEST
        );
    }

    #[test]
    fn input_digest_hashes_the_resolved_scope_and_every_part_of_the_input() {
        let offer = golden_offer();
        let base = offer
            .input_digest(&scope(), &lead_actor())
            .expect("base digest");

        // The request's own scope spelling is not hashed: the resolved scope is.
        assert_eq!(
            offer
                .clone()
                .with_scope("mob.alpha", WorkNamespace::default())
                .input_digest(&scope(), &lead_actor())
                .expect("explicit scope digest"),
            base
        );

        let mut different = BTreeSet::from([base]);
        let mut expect_new = |digest: String, what: &str| {
            assert!(different.insert(digest), "{what} did not change the digest");
        };
        let by_lead = |request: &OfferWorkOrderRequest| {
            request
                .input_digest(&scope(), &lead_actor())
                .expect("digest")
        };

        // The envelope of an offer.
        expect_new(
            offer
                .input_digest(
                    &WorkOrderScope::new("mob.beta", WorkNamespace::default()),
                    &lead_actor(),
                )
                .expect("digest"),
            "realm",
        );
        expect_new(
            offer
                .input_digest(
                    &WorkOrderScope::new("mob.alpha", WorkNamespace::new("other").expect("ns")),
                    &lead_actor(),
                )
                .expect("digest"),
            "namespace",
        );
        expect_new(
            offer
                .input_digest(&scope(), &reviewer_actor())
                .expect("digest"),
            "actor",
        );

        // Each part of a transfer offer, one at a time.
        let terms = offer.terms.clone();
        expect_new(
            by_lead(
                &OfferWorkOrderRequest::transfer(WorkOrderDesignation::local(lead()), item_id(), 7)
                    .with_terms(terms.clone()),
            ),
            "acceptor",
        );
        expect_new(
            by_lead(
                &OfferWorkOrderRequest::transfer(reviewer_designation(), item_id(), 8)
                    .with_terms(terms.clone()),
            ),
            "item revision",
        );
        expect_new(
            by_lead(
                &OfferWorkOrderRequest::transfer(
                    reviewer_designation(),
                    WorkItemId::new("work_0002").expect("other item"),
                    7,
                )
                .with_terms(terms.clone()),
            ),
            "item id",
        );
        let mut no_expiry = terms.clone();
        no_expiry.offer_expires_at = None;
        expect_new(by_lead(&offer.clone().with_terms(no_expiry)), "expiry");
        let mut no_lease = terms.clone();
        no_lease.holder_lease_seconds = None;
        expect_new(by_lead(&offer.clone().with_terms(no_lease)), "lease");
        let mut no_note = terms;
        no_note.note = None;
        expect_new(by_lead(&offer.clone().with_terms(no_note)), "terms note");
        expect_new(
            by_lead(&offer.with_supersedes(WorkOrderId::new("order_older").expect("older"))),
            "supersedes",
        );
        // The other side's order id, which only a counterpart's offer names.
        let by_counterpart = |request: &OfferWorkOrderRequest| {
            request
                .input_digest(&scope(), &counterpart_actor())
                .expect("digest")
        };
        let inbound = golden_inbound();
        expect_new(by_counterpart(&inbound), "an inbound offer");
        expect_new(
            by_counterpart(&inbound.clone().with_counterpart_order(
                WorkCounterpartOrderRef::new("order_remote_8").expect("counterpart order"),
            )),
            "counterpart order",
        );
        let mut unnamed = inbound;
        unnamed.counterpart_order = None;
        expect_new(by_counterpart(&unnamed), "no counterpart order");

        // Each part of an assign offer.
        let assign = golden_assign();
        expect_new(by_lead(&assign), "an assign offer");
        let reproposed = |item: ProposedWorkItem| {
            let mut request = golden_assign();
            request.subject = WorkOrderSubject::Proposed(item);
            request
        };
        expect_new(
            by_lead(&reproposed(
                ProposedWorkItem::new("Review the notes again").with_description("Second pass"),
            )),
            "title",
        );
        expect_new(
            by_lead(&reproposed(
                ProposedWorkItem::new("Review the notes").with_description("Third pass"),
            )),
            "description",
        );
        expect_new(
            by_lead(&reproposed(ProposedWorkItem::new("Review the notes"))),
            "no description",
        );
        let mut other_parent = golden_assign();
        other_parent.parent = Some(WorkOrderParent::new(
            WorkItemId::new("work_0009").expect("parent item"),
        ));
        expect_new(by_lead(&other_parent), "parent");
        let mut no_parent = golden_assign();
        no_parent.parent = None;
        expect_new(by_lead(&no_parent), "no parent");

        // The envelope of an input on an existing order.
        let by_reviewer = |request: &WorkOrderInputRequest| {
            request
                .input_digest(&scope(), &reviewer_actor())
                .expect("digest")
        };
        let input = |version: u64, input: WorkOrderInput| {
            WorkOrderInputRequest::new(order_id(), version, input)
        };
        expect_new(
            by_reviewer(&input(1, WorkOrderInput::accept())),
            "input kind",
        );
        expect_new(
            by_reviewer(&input(2, WorkOrderInput::accept())),
            "expected version",
        );
        expect_new(
            by_reviewer(&WorkOrderInputRequest::new(
                WorkOrderId::new("order_0002").expect("other order"),
                1,
                WorkOrderInput::accept(),
            )),
            "order id",
        );
        // A withdrawal without a reason and an acceptance differ only by the
        // input kind; both have empty content.
        expect_new(
            by_reviewer(&input(1, WorkOrderInput::withdraw())),
            "withdraw",
        );

        // A reason: its code, its note.
        let reason = WorkOrderReason::new(WorkOrderReasonCode::ProtocolUnsupported);
        expect_new(
            by_reviewer(&input(1, WorkOrderInput::decline(reason.clone()))),
            "decline",
        );
        expect_new(
            by_reviewer(&input(
                1,
                WorkOrderInput::decline(WorkOrderReason::new(WorkOrderReasonCode::Unspecified)),
            )),
            "reason code",
        );
        expect_new(
            by_reviewer(&input(
                1,
                WorkOrderInput::decline(reason.clone().with_note("not this release")),
            )),
            "reason note",
        );
        expect_new(
            by_reviewer(&input(1, WorkOrderInput::withdraw_because(reason.clone()))),
            "a stated withdraw reason",
        );

        // A closure: its outcome, its evidence, the order of its evidence,
        // its reason.
        let first = WorkOrderEvidenceRef::item("ev-1");
        let second = WorkOrderEvidenceRef::item("ev-2");
        let close = |outcome, evidence: Vec<WorkOrderEvidenceRef>| {
            input(2, WorkOrderInput::close(outcome, evidence))
        };
        expect_new(
            by_reviewer(&close(
                WorkOrderCloseOutcome::Completed,
                vec![first.clone(), second.clone()],
            )),
            "close",
        );
        expect_new(
            by_reviewer(&close(
                WorkOrderCloseOutcome::Failed,
                vec![first.clone(), second.clone()],
            )),
            "close outcome",
        );
        expect_new(
            by_reviewer(&close(
                WorkOrderCloseOutcome::Completed,
                vec![second.clone(), first.clone()],
            )),
            "evidence order",
        );
        expect_new(
            by_reviewer(&close(
                WorkOrderCloseOutcome::Completed,
                vec![first.clone()],
            )),
            "evidence count",
        );
        // A counterpart's mirrored closure: the evidence kind and digest.
        let mirrored = |kind: &str, digest: &str| {
            close(
                WorkOrderCloseOutcome::Completed,
                vec![WorkOrderEvidenceRef::counterpart_digest(kind, digest)],
            )
            .input_digest(&scope(), &counterpart_actor())
            .expect("digest")
        };
        expect_new(mirrored("report", "sha256:cc"), "a mirrored closure");
        expect_new(mirrored("log", "sha256:cc"), "evidence kind");
        expect_new(mirrored("report", "sha256:dd"), "evidence digest");
        expect_new(
            by_reviewer(&input(
                2,
                WorkOrderInput::close_because(
                    WorkOrderCloseOutcome::Completed,
                    vec![first, second],
                    reason,
                ),
            )),
            "close reason",
        );
    }

    #[test]
    fn two_requests_of_one_meaning_have_one_digest() {
        let by_reviewer = |input: WorkOrderInput| {
            WorkOrderInputRequest::new(order_id(), 1, input)
                .input_digest(&scope(), &reviewer_actor())
                .expect("digest")
        };
        // A reason that may be left out and says nothing is the same as
        // none: on a withdrawal and on a closure.
        assert_eq!(
            by_reviewer(WorkOrderInput::withdraw_because(WorkOrderReason::default())),
            by_reviewer(WorkOrderInput::withdraw())
        );
        assert_eq!(
            by_reviewer(WorkOrderInput::close_because(
                WorkOrderCloseOutcome::Failed,
                Vec::new(),
                WorkOrderReason::default(),
            )),
            by_reviewer(WorkOrderInput::close(
                WorkOrderCloseOutcome::Failed,
                Vec::new()
            ))
        );
        // A reason that says something is hashed.
        assert_ne!(
            by_reviewer(WorkOrderInput::withdraw_because(WorkOrderReason::new(
                WorkOrderReasonCode::ProtocolUnsupported
            ))),
            by_reviewer(WorkOrderInput::withdraw())
        );
        // What a decision record keeps is the same one form.
        let stated = |input: WorkOrderInput| {
            WorkOrderInputRequest::new(order_id(), 1, input)
                .stated_reason()
                .cloned()
        };
        assert_eq!(stated(WorkOrderInput::withdraw()), None);
        assert_eq!(
            stated(WorkOrderInput::withdraw_because(WorkOrderReason::default())),
            None
        );
        assert_eq!(
            stated(WorkOrderInput::close_because(
                WorkOrderCloseOutcome::Failed,
                Vec::new(),
                WorkOrderReason::default(),
            )),
            None
        );
        assert_eq!(stated(WorkOrderInput::accept()), None);
        let said = WorkOrderReason::new(WorkOrderReasonCode::ProtocolUnsupported);
        assert_eq!(
            stated(WorkOrderInput::withdraw_because(said.clone())),
            Some(said)
        );
        assert_eq!(
            stated(WorkOrderInput::decline(WorkOrderReason::default())),
            Some(WorkOrderReason::default())
        );

        // A decline always states its reason, in one spelling.
        let text = canonical_text_of(
            &WorkOrderInputRequest::new(
                order_id(),
                1,
                WorkOrderInput::decline(WorkOrderReason::default()),
            )
            .digest_body(&scope(), &reviewer_actor()),
        );
        assert!(
            text.contains(r#""content":{"reason":{"code":"unspecified"}}"#),
            "{text}"
        );
    }

    #[test]
    fn a_stored_digest_is_read_by_its_form_and_never_compared_as_text() {
        let accept = WorkOrderInputRequest::new(order_id(), 1, WorkOrderInput::accept());
        let matches = |request: &WorkOrderInputRequest, stored: &str| {
            request.matches_stored_digest(&scope(), &reviewer_actor(), stored)
        };

        // The form is read from the stored text.
        assert_eq!(
            WorkOrderDigestForm::of_stored(GOLDEN_ACCEPT_DIGEST).expect("form"),
            WorkOrderDigestForm::V1
        );
        assert_eq!(WorkOrderDigestForm::CURRENT.name(), "v1");

        // The same request: a replay. Other content under the key: a conflict.
        assert!(matches(&accept, GOLDEN_ACCEPT_DIGEST).expect("replay"));
        let other = WorkOrderInputRequest::new(order_id(), 2, WorkOrderInput::accept());
        assert!(!matches(&other, GOLDEN_ACCEPT_DIGEST).expect("conflict"));
        // The same for an offer.
        assert!(
            golden_offer()
                .matches_stored_digest(&scope(), &lead_actor(), GOLDEN_OFFER_DIGEST)
                .expect("replay")
        );
        assert!(
            !golden_offer()
                .matches_stored_digest(&scope(), &lead_actor(), GOLDEN_ACCEPT_DIGEST)
                .expect("conflict")
        );

        // A form this build does not know is never called a conflict.
        let hex = GOLDEN_ACCEPT_DIGEST
            .strip_prefix("v1:sha256:")
            .expect("golden digest");
        let later = format!("v2:sha256:{hex}");
        for result in [
            matches(&accept, &later),
            matches(&other, &later),
            golden_offer().matches_stored_digest(&scope(), &lead_actor(), &later),
        ] {
            assert!(
                matches!(&result, Err(WorkOrderError::DigestFormUnknown { form }) if form == "v2"),
                "{result:?}"
            );
        }
        assert!(matches!(
            WorkOrderDigestForm::of_stored(&later),
            Err(WorkOrderError::DigestFormUnknown { .. })
        ));
        // The form's name decides: a later form may hash otherwise and write
        // another number of digits, and is still a form this build does not
        // know, never a digest this module did not write.
        let later_hash = format!("v2:sha512:{hex}{hex}");
        let later_length = format!("v2:sha256:{}", &hex[..32]);
        for later in [later_hash.as_str(), later_length.as_str()] {
            let result = matches(&accept, later);
            assert!(
                matches!(&result, Err(WorkOrderError::DigestFormUnknown { form }) if form == "v2"),
                "{later:?}: {result:?}"
            );
        }

        // A name is at most 16 ASCII lowercase letters and digits, the form's and
        // the hash's alike. At the limit a later form is still read as one.
        let at_limit = format!("{}:sha256:{hex}", "v".repeat(16));
        let result = matches(&accept, &at_limit);
        assert!(
            matches!(&result, Err(WorkOrderError::DigestFormUnknown { form }) if form.len() == 16),
            "{result:?}"
        );

        // No form, or not a digest of this module at all. A name past the
        // limit, or with any other character, is no name: a later form that
        // wrote one would be read as malformed, so none may.
        let upper = format!("v1:sha256:{}", hex.to_uppercase());
        let short = format!("v1:sha256:{}", &hex[..63]);
        let other_hash = format!("v1:md5:{hex}");
        let upper_form = format!("V1:sha256:{hex}");
        let no_form = format!("sha256:{hex}");
        let empty_form = format!(":sha256:{hex}");
        let long_form = format!("{}:sha256:{hex}", "v".repeat(17));
        let long_hash = format!("v2:{}:{hex}", "s".repeat(17));
        let hyphen_hash = format!("v2:sha3-256:{hex}");
        let hyphen_form = format!("v-2:sha256:{hex}");
        for malformed in [
            no_form.as_str(),
            hex,
            "",
            "v1",
            "v1:sha256:",
            upper.as_str(),
            short.as_str(),
            other_hash.as_str(),
            upper_form.as_str(),
            empty_form.as_str(),
            long_form.as_str(),
            long_hash.as_str(),
            hyphen_hash.as_str(),
            hyphen_form.as_str(),
        ] {
            let result = matches(&accept, malformed);
            assert!(
                matches!(result, Err(WorkOrderError::DigestMalformed)),
                "{malformed:?}: {result:?}"
            );
        }
    }

    #[test]
    fn a_designation_is_pinned_by_one_function_and_an_unseated_member_is_no_party() {
        let member = WorkOrderDesignation::local(reviewer());
        // A member with a standing seat is pinned to it.
        assert_eq!(
            member
                .pin(WorkOrderPinFact::LocalSeat(Some(reviewer_seat())))
                .expect("pinned"),
            *reviewer_actor().party()
        );
        // A member with no standing seat is refused, typed.
        assert!(matches!(
            member.pin(WorkOrderPinFact::LocalSeat(None)),
            Err(WorkOrderError::Refused(WorkOrderRefusal::AcceptorNotSeated))
        ));
        // An owner that is no mob member is pinned with no seat, and never
        // with one.
        let person = WorkOrderDesignation::local(WorkOwnerKey::principal("user-17").expect("key"));
        let pinned = person
            .pin(WorkOrderPinFact::LocalSeat(None))
            .expect("principal party");
        assert_eq!(pinned.seat(), None);
        assert_eq!(pinned.canonical(), "local@-:principal:user-17");
        assert!(matches!(
            person.pin(WorkOrderPinFact::LocalSeat(Some(reviewer_seat()))),
            Err(WorkOrderError::Graph(WorkGraphError::InvalidInput(_)))
        ));
        // The other side is pinned to its declaration's generation; with no
        // standing declaration it is refused.
        let other_side = WorkOrderDesignation::counterpart(
            exchange(),
            WorkCounterpartPartyRef::new("ops").expect("party ref"),
        );
        assert_eq!(
            other_side
                .pin(WorkOrderPinFact::ExchangeGeneration(Some(4)))
                .expect("pinned"),
            *counterpart_actor().party()
        );
        assert!(matches!(
            other_side.pin(WorkOrderPinFact::ExchangeGeneration(None)),
            Err(WorkOrderError::Refused(WorkOrderRefusal::AuthorityNotLive))
        ));
        // An answer about the other kind of designation is the host's error.
        assert!(matches!(
            other_side.pin(WorkOrderPinFact::LocalSeat(Some(reviewer_seat()))),
            Err(WorkOrderError::Graph(WorkGraphError::InvalidInput(_)))
        ));
        assert!(matches!(
            member.pin(WorkOrderPinFact::ExchangeGeneration(Some(4))),
            Err(WorkOrderError::Graph(WorkGraphError::InvalidInput(_)))
        ));
        // The pin and the designation are inverse on every party.
        for party in [
            reviewer_actor().party(),
            counterpart_actor().party(),
            &pinned,
        ] {
            let fact = match party.seat() {
                Some(seat) => WorkOrderPinFact::LocalSeat(Some(seat)),
                None if party.is_local() => WorkOrderPinFact::LocalSeat(None),
                None => WorkOrderPinFact::ExchangeGeneration(Some(4)),
            };
            assert_eq!(&party.designation().pin(fact).expect("pinned"), party);
        }

        // An unseated mob member can be neither built nor decoded, as a
        // party of a record or anywhere a party is stored.
        assert!(WorkOrderParty::local(reviewer()).is_err());
        let unseated = json!({
            "kind": "local",
            "key": {"kind": "agent", "id": "mob/alpha/agent/reviewer"}
        });
        assert!(serde_json::from_value::<WorkOrderParty>(unseated.clone()).is_err());
        let mut record = accepted_transfer_json();
        record["acceptor"] = unseated;
        assert!(serde_json::from_value::<WorkOrder>(record).is_err());
        // Nor a seat on an owner that is no mob member.
        assert!(
            serde_json::from_value::<WorkOrderParty>(json!({
                "kind": "local",
                "key": {"kind": "principal", "id": "user-17"},
                "seat": {"mob_incarnation": INCARNATION, "member_generation": 1}
            }))
            .is_err()
        );
    }

    #[test]
    fn canonical_json_orders_keys_by_bytes_omits_absent_fields_and_refuses_fractions() {
        let body = json!({
            "b": [3, {"z": true, "a": null}],
            "a": {"k2": "v", "k10": -4},
            "B": "upper sorts before lower"
        });
        assert_eq!(
            canonical_text_of(&body),
            r#"{"B":"upper sorts before lower","a":{"k10":-4,"k2":"v"},"b":[3,{"a":null,"z":true}]}"#
        );
        assert!(canonical_input_bytes(&json!({"ratio": 0.5})).is_err());

        // An absent optional is omitted from the body, not written as null,
        // so a field added later leaves earlier digests as they were.
        let bare = OfferWorkOrderRequest::transfer(reviewer_designation(), item_id(), 7);
        let text = canonical_text_of(&bare.digest_body(&scope(), &lead_actor()));
        assert!(!text.contains("null"), "{text}");
        for absent in [
            "supersedes",
            "parent",
            "counterpart_order",
            "note",
            "offer_expires_at_ms",
        ] {
            assert!(!text.contains(absent), "{absent} was written: {text}");
        }
        assert!(text.contains(r#""terms":{}"#), "{text}");
    }

    // The six rows below are rows of the new offer's member check alone: a
    // pure comparison of what a commit pinned with an answer a host gave.
    // Every answer in them is a value built in the row. They are not the
    // acceptance rows of the commit that will ask the check (refused before
    // an apply in this load; eligible after an apply to the current seat;
    // closed again after the next load): those need a host that gives the
    // answer. They prove nothing about whether a host tells the truth about
    // its declarations or about the load.

    const NOT_LIVE: WorkOrderRefusal = WorkOrderRefusal::AuthorityNotLive;

    /// The member check's verdict for a new offer to the reviewer in its
    /// seat, made by `offerer`.
    fn offer_check(fact: WorkOfferApplyFact, offerer: &WorkActor) -> Result<(), WorkOrderError> {
        fact.admit_new_offer(reviewer_seat(), offerer.party())
    }

    #[test]
    fn offer_check_refuses_a_declared_member_with_no_apply_in_this_load() {
        // A declaration names the member and no apply stands in this load.
        // An apply made in an earlier load is this same answer.
        let refused = offer_check(WorkOfferApplyFact::NotApplied, &lead_actor());
        assert_eq!(refusal_of(refused), NOT_LIVE);
    }

    #[test]
    fn offer_check_admits_only_an_apply_to_exactly_the_pinned_seat() {
        // The apply the host answers with pinned the seat this commit
        // pinned. To admit is this check's verdict only, subject to every
        // other check of the offer; for an offer of an exchange the
        // exchange's own standing is a second condition at the same commit.
        let applied = WorkOfferApplyFact::AppliedInThisLoad(reviewer_seat());
        assert!(offer_check(applied, &lead_actor()).is_ok());
        assert!(offer_check(applied, &counterpart_actor()).is_ok());
        // The member placed again: an apply to another generation of the
        // member, or to another incarnation of its mob, admits nothing.
        let later_mob: MobIncarnationId = LATER_INCARNATION.parse().expect("later incarnation");
        for other in [
            WorkMemberSeat::new(incarnation(), 2),
            WorkMemberSeat::new(later_mob, 1),
        ] {
            let fact = WorkOfferApplyFact::AppliedInThisLoad(other);
            let refused = offer_check(fact, &lead_actor());
            assert_eq!(refusal_of(refused), NOT_LIVE, "{other:?}");
        }
    }

    #[test]
    fn offer_check_refuses_again_when_the_next_load_answers_not_applied() {
        // After an admitting answer the answer of the next load is "not
        // applied", and that refuses again: the check keeps nothing between
        // two calls. The answer has no variant for an apply of another load:
        // honestly given, that is "not applied". That a host gives it so is
        // not shown by this row.
        let applied = WorkOfferApplyFact::AppliedInThisLoad(reviewer_seat());
        assert!(offer_check(applied, &lead_actor()).is_ok());
        let refused = offer_check(WorkOfferApplyFact::NotApplied, &lead_actor());
        assert_eq!(refusal_of(refused), NOT_LIVE);
        assert!(offer_check(applied, &lead_actor()).is_ok());
    }

    #[test]
    fn offer_check_admits_a_member_no_declaration_names() {
        // "Not declared" is built here as a KNOWN answer: the host read its
        // table and no declaration names the member. No missing and no
        // unknown answer maps to it: the answer's type has no default, which
        // is asserted at compile time beside the type, and a host that
        // could not read answers "not known". It admits where the offerer the
        // commit pinned is no counterpart, whatever the pinned seat.
        let known = WorkOfferApplyFact::NotDeclared;
        for seat in [reviewer_seat(), lead_seat()] {
            let admitted = known.admit_new_offer(seat, lead_actor().party());
            assert!(admitted.is_ok(), "{seat:?}");
        }
    }

    #[test]
    fn offer_check_refusal_is_the_one_authority_not_live() {
        // Each refusing answer gives the same value, and through it the same
        // wire form, as the pin's refusal of a counterpart that has no
        // standing declaration.
        let other_side = WorkOrderDesignation::counterpart(
            exchange(),
            WorkCounterpartPartyRef::new("ops").expect("party ref"),
        );
        let pinned = other_side.pin(WorkOrderPinFact::ExchangeGeneration(None));
        let pin_refusal = refusal_of(pinned.map(|_| ()));
        let pin_wire = serde_json::to_value(&pin_refusal).expect("refusal json");
        let wire = json!({"code": "authority_not_live"});
        assert_eq!(pin_wire, wire);
        let other_seat = WorkMemberSeat::new(incarnation(), 2);
        for (fact, offerer) in [
            (WorkOfferApplyFact::NotApplied, lead_actor()),
            (
                WorkOfferApplyFact::AppliedInThisLoad(other_seat),
                lead_actor(),
            ),
            (WorkOfferApplyFact::NotDeclared, counterpart_actor()),
        ] {
            let refusal = refusal_of(offer_check(fact, &offerer));
            let refusal_wire = serde_json::to_value(&refusal).expect("refusal json");
            assert_eq!(refusal, pin_refusal, "{fact:?}");
            assert_eq!(refusal_wire, wire, "{fact:?}");
        }
    }

    #[test]
    fn offer_check_refuses_not_declared_for_an_offer_of_a_pair() {
        // An offer of a pair is one whose pinned offerer is the other side
        // of an exchange, and its acceptor is a member a declaration names:
        // "not declared" cannot be true of it, so the check refuses it
        // there. The same answer for an offerer of this graph admits.
        let known = WorkOfferApplyFact::NotDeclared;
        let refused = offer_check(known, &counterpart_actor());
        assert_eq!(refusal_of(refused), NOT_LIVE);
        assert!(offer_check(known, &lead_actor()).is_ok());
    }

    // The eight rows below are rows of the fold alone: the pin and the
    // member check of a new offer, folded once into one pure function. Every
    // answer in them is a value built in the row. They are not rows of the
    // commit that will ask the fold, and they do not show that a commit asks
    // a host both questions, in which order it asks, what a door answers, or
    // that two refusals take the same time.

    /// The four answers a host can give about a seat.
    fn fold_seat_answers() -> [WorkOrderPinFact; 4] {
        [
            WorkOrderPinFact::LocalSeat(Some(reviewer_seat())),
            WorkOrderPinFact::LocalSeat(None),
            WorkOrderPinFact::ExchangeGeneration(Some(4)),
            WorkOrderPinFact::ExchangeGeneration(None),
        ]
    }

    /// The answers a host can give about an apply: none declared, an apply
    /// to the reviewer's seat, an apply to another seat, none applied.
    fn fold_apply_answers() -> [WorkOfferApplyFact; 4] {
        [
            WorkOfferApplyFact::NotDeclared,
            WorkOfferApplyFact::AppliedInThisLoad(reviewer_seat()),
            WorkOfferApplyFact::AppliedInThisLoad(lead_seat()),
            WorkOfferApplyFact::NotApplied,
        ]
    }

    /// The three kinds of acceptor a request can name: a mob member, an
    /// owner that is no mob member, the other side of an exchange.
    fn fold_designations() -> [WorkOrderDesignation; 3] {
        [
            reviewer_designation(),
            WorkOrderDesignation::local(WorkOwnerKey::principal("user-17").expect("key")),
            WorkOrderDesignation::counterpart(
                exchange(),
                WorkCounterpartPartyRef::new("ops").expect("party ref"),
            ),
        ]
    }

    /// The pin followed by the member check, with no fold: the party where
    /// both give one.
    fn pin_then_member_check(
        acceptor: &WorkOrderDesignation,
        seat: WorkOrderPinFact,
        apply: WorkOfferApplyFact,
        offerer: &WorkOrderParty,
    ) -> Option<WorkOrderParty> {
        let party = acceptor.pin(seat).ok()?;
        let pinned = party.seat()?;
        apply.admit_new_offer(pinned, offerer).ok()?;
        Some(party)
    }

    #[test]
    fn new_offer_acceptor_gets_one_refusal_for_every_fact_about_the_acceptor() {
        // For a member's key every combination that is not admitted gives
        // the one value, whatever refused: no seat, a wrong kind of answer,
        // no apply, an apply to another seat, "not declared" for an offer of
        // a pair. One value and one wire form.
        let member = reviewer_designation();
        let wire = json!({"code": "authority_not_live"});
        let mut refused = 0;
        for seat in fold_seat_answers() {
            for apply in fold_apply_answers() {
                for actor in [lead_actor(), counterpart_actor()] {
                    let offerer = actor.party();
                    let folded = member.pin_new_offer_acceptor(seat, apply, offerer);
                    if folded.is_ok() {
                        continue;
                    }
                    let refusal = refusal_of(folded.map(|_| ()));
                    let refusal_wire = serde_json::to_value(&refusal).expect("refusal json");
                    assert_eq!(refusal, NOT_LIVE, "{seat:?} {apply:?}");
                    assert_eq!(refusal_wire, wire, "{seat:?} {apply:?}");
                    refused += 1;
                }
            }
        }
        assert_eq!(refused, 29);
    }

    #[test]
    fn new_offer_acceptor_is_admitted_exactly_where_the_member_check_admits() {
        // Over every combination of the inert inputs for a member's key the
        // fold is compared with the pin followed by the member check: it
        // gives a party exactly where both give one, and the same party.
        let member = reviewer_designation();
        let mut admitted = 0;
        for seat in fold_seat_answers() {
            for apply in fold_apply_answers() {
                for actor in [lead_actor(), counterpart_actor()] {
                    let offerer = actor.party();
                    let folded = member.pin_new_offer_acceptor(seat, apply, offerer);
                    let folded = folded.ok();
                    let by_parts = pin_then_member_check(&member, seat, apply, offerer);
                    assert_eq!(folded, by_parts, "{seat:?} {apply:?}");
                    admitted += usize::from(folded.is_some());
                }
            }
        }
        // Three of the thirty-two: a seat that no declaration names for an
        // offerer of this graph, and a seat with an apply to that very seat
        // for either offerer.
        assert_eq!(admitted, 3);
    }

    #[test]
    fn new_offer_acceptor_is_never_answered_acceptor_not_seated() {
        // Over every kind of acceptor and every combination of the inert
        // inputs the fold never gives the pin's refusal for a missing seat.
        let mut seen = 0;
        for acceptor in fold_designations() {
            for seat in fold_seat_answers() {
                for apply in fold_apply_answers() {
                    for actor in [lead_actor(), counterpart_actor()] {
                        let offerer = actor.party();
                        let folded = acceptor.pin_new_offer_acceptor(seat, apply, offerer);
                        let not_seated = matches!(
                            folded,
                            Err(WorkOrderError::Refused(WorkOrderRefusal::AcceptorNotSeated))
                        );
                        assert!(!not_seated, "{seat:?} {apply:?}");
                        seen += 1;
                    }
                }
            }
        }
        assert_eq!(seen, 96);
    }

    #[test]
    fn new_offer_acceptor_of_a_pair_gets_the_same_one_refusal() {
        // The offerer is the other side of an exchange and the member has no
        // seat: the one value under each apply answer.
        let member = reviewer_designation();
        let other_side = counterpart_actor();
        let no_seat = WorkOrderPinFact::LocalSeat(None);
        for apply in fold_apply_answers() {
            let offerer = other_side.party();
            let folded = member.pin_new_offer_acceptor(no_seat, apply, offerer);
            let refusal = refusal_of(folded.map(|_| ()));
            assert_eq!(refusal, NOT_LIVE, "{apply:?}");
        }
    }

    #[test]
    fn new_offer_acceptor_that_is_no_mob_member_is_pinned_as_the_pin_pins_it() {
        // An owner that is no mob member cannot be named by a declaration:
        // the fold is the pin, whatever the apply answer and the offerer.
        let person = WorkOrderDesignation::local(WorkOwnerKey::principal("user-17").expect("key"));
        for seat in fold_seat_answers() {
            let pinned = format!("{:?}", person.pin(seat));
            for apply in fold_apply_answers() {
                for actor in [lead_actor(), counterpart_actor()] {
                    let offerer = actor.party();
                    let folded = person.pin_new_offer_acceptor(seat, apply, offerer);
                    assert_eq!(format!("{folded:?}"), pinned, "{seat:?} {apply:?}");
                }
            }
        }
    }

    #[test]
    fn new_offer_acceptor_that_is_the_other_side_of_an_exchange_gets_the_pins_answer() {
        // An offer to the other side of an exchange is the offering half of
        // a pair: the fold is the pin, whatever the apply answer and the
        // offerer.
        let other_side = WorkOrderDesignation::counterpart(
            exchange(),
            WorkCounterpartPartyRef::new("ops").expect("party ref"),
        );
        for seat in fold_seat_answers() {
            let pinned = format!("{:?}", other_side.pin(seat));
            for apply in fold_apply_answers() {
                for actor in [lead_actor(), counterpart_actor()] {
                    let offerer = actor.party();
                    let folded = other_side.pin_new_offer_acceptor(seat, apply, offerer);
                    assert_eq!(format!("{folded:?}"), pinned, "{seat:?} {apply:?}");
                }
            }
        }
    }

    #[test]
    fn new_offer_acceptor_with_both_answers_absent_is_the_first_forms_case() {
        // A service that has no answer to give hands in no seat and "not
        // applied": a member gets the one value and a principal is pinned.
        let no_seat = WorkOrderPinFact::LocalSeat(None);
        let absent = WorkOfferApplyFact::NotApplied;
        let actor = lead_actor();
        let offerer = actor.party();
        let member = reviewer_designation();
        let folded = member.pin_new_offer_acceptor(no_seat, absent, offerer);
        let refusal = refusal_of(folded.map(|_| ()));
        assert_eq!(refusal, NOT_LIVE);
        let person = WorkOrderDesignation::local(WorkOwnerKey::principal("user-17").expect("key"));
        let folded = person.pin_new_offer_acceptor(no_seat, absent, offerer);
        let pinned = folded.expect("a principal is pinned");
        assert_eq!(pinned.seat(), None);
    }

    #[test]
    fn new_offer_acceptor_of_the_member_shape_gets_the_one_value_for_a_wrong_kind_of_answer() {
        // An answer about an exchange for a member's key is a fault of the
        // asking code. The pin calls it invalid input; the fold gives the one
        // value, so that such a fault cannot make the answer differ by
        // acceptor. The fault is the host's to record.
        let member = reviewer_designation();
        let actor = lead_actor();
        let offerer = actor.party();
        for seat in [
            WorkOrderPinFact::ExchangeGeneration(Some(4)),
            WorkOrderPinFact::ExchangeGeneration(None),
        ] {
            assert!(matches!(
                member.pin(seat),
                Err(WorkOrderError::Graph(WorkGraphError::InvalidInput(_)))
            ));
            for apply in fold_apply_answers() {
                let folded = member.pin_new_offer_acceptor(seat, apply, offerer);
                let refusal = refusal_of(folded.map(|_| ()));
                assert_eq!(refusal, NOT_LIVE, "{seat:?} {apply:?}");
            }
        }
    }

    // The row below stands apart from the rows above: those are rows of
    // the answers a host gives from a read of its declaration. "Not known"
    // is the absence of one.

    #[test]
    fn an_apply_the_host_could_not_read_decides_nothing_and_is_ask_again() {
        // The member check answers the refusal that says to ask again,
        // whatever the pinned seat and the offerer. So does the fold for a
        // member's key, under every answer about the seat, before the seat
        // is looked at. An owner that is no mob member and the other side
        // of an exchange are pinned as the pin pins them: no apply is read
        // for them.
        let not_known = WorkOfferApplyFact::NotKnown;
        let ask_again = WorkOrderRefusal::AuthorityNotKnown;
        let wire = json!({"code": "authority_not_known"});
        let member = reviewer_designation();
        for actor in [lead_actor(), counterpart_actor()] {
            let offerer = actor.party();
            for seat in [reviewer_seat(), lead_seat()] {
                let refused = not_known.admit_new_offer(seat, offerer);
                assert_eq!(refusal_of(refused), ask_again, "{seat:?}");
            }
            for seat in fold_seat_answers() {
                let folded = member.pin_new_offer_acceptor(seat, not_known, offerer);
                let refusal = refusal_of(folded.map(|_| ()));
                let refusal_wire = serde_json::to_value(&refusal).expect("refusal json");
                assert_eq!(refusal, ask_again, "{seat:?}");
                assert_eq!(refusal_wire, wire, "{seat:?}");
                for other in &fold_designations()[1..] {
                    let pinned = format!("{:?}", other.pin(seat));
                    let folded = other.pin_new_offer_acceptor(seat, not_known, offerer);
                    assert_eq!(format!("{folded:?}"), pinned, "{seat:?}");
                }
            }
        }
    }
}
