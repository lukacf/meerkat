//! Work order exchange: the host's declaration of which mob may exchange
//! work orders with which.
//!
//! Served for the mobs of ONE host: the host's doors apply and read a
//! declaration (`meta/workgraph/exchanges/*`), a member a row names as
//! its acceptor takes a new local offer only after an apply reached its
//! seat in this load of its mob, and the host's carrier takes an order
//! across under a row whose two mobs are both this host's
//! (`unified_runtime/work_order_carrier.rs`). NOT served: a row whose
//! other mob is another gateway's (`to_gateway`, `from_gateway`). No
//! order crosses gateways yet and no port reads a row's route. The crate
//! exports none of this module. The table's own lookups by a bound party
//! and its binding of a side (`offered_by`, `offer_through`,
//! `offered_from_gateway`, `bind`, and what only they use) are compiled
//! for tests only: they read a stored table for this module's rows and are
//! no answer of the exchange, whose every answer is the lifecycle
//! machine's. What else nothing but its own rows calls carries its own
//! `dead_code` allowance.
//!
//! Two mobs exchange an order only under a row of this declaration. A row is
//! one direction: the members of one mob that may offer, and the one member
//! of another mob that may accept. Nothing here is derived from a name an
//! agent supplies: the host writes the declaration, an agent names a pair id
//! at most, and a pair id only picks among the rows declared for the party
//! the runtime bound the agent to.
//!
//! # The declaration
//!
//! The host gives it as one TOML document:
//!
//! ```toml
//! [work_order_exchange]
//! revision = 4
//!
//! [[work_order_exchange.pair]]
//! id = "ops-to-research"
//! label = "the research team's front desk"
//! offerer_mob = "ops"
//! offerer_members = ["liaison"]  # ["*"] is every member of that mob
//! acceptor_mob = "research"
//! acceptor_member = "intake"     # exactly one member
//! disclose = ["title"]           # absent: title, description and terms
//! ```
//!
//! `to_gateway` (the offering host; a contact) and `from_gateway` (the
//! accepting host; the label of a control grant) say that the other mob is
//! another gateway's. A row with neither names two mobs of this host. Every
//! key is closed: a key this release does not know is an error, never an
//! ignored key, because an ignored key could widen a row.
//!
//! `offerer_members = ["*"]` admits every member of the offering mob, and
//! such a row is served between two mobs of this host as a row of named
//! members is. It is a scope, not a grant beyond it: the members of that
//! one mob, to that one acceptor, under that one pair. A member offers
//! under it only from a seat the operator's apply marked, and an apply
//! marks every member the offering mob seats as active at that moment, by
//! the mob's own typed answer: a member whose retirement is under way is
//! not marked (it is leaving, and makes no new offer), and one seated
//! later offers nothing until the next apply. A temporary helper the mob
//! seats is a member like any other, and the end of its seat is handled
//! as any seat's end is. The offering member's name crosses to the other
//! side with its offer, as under a row that names it: the accepting side
//! must be able to tell who offered, and the host declared the row.
//!
//! This release reads a row of another gateway and serves none. The host's
//! owner applies no declaration that holds one, and the refusal is one
//! typed value, with the id of the first such row
//! ([`ExchangeApplyRefusal::RouteNotServed`]): an apply is refused before
//! the record is read, and a launch whose options carry one is refused
//! whole, so the owner does not open and the gateway serves nothing. A
//! row of that kind that an earlier development build stored is read and
//! kept, admits no use, and is shown as not served
//! ([`ExchangePair::served`]).
//!
//! # Revisions, generations and withdrawn rows
//!
//! A declaration carries a revision. The applied declaration is kept as one
//! realm document of the host
//! ([`PersistentMetadataStore::realm_document`]): the host's own, one for
//! all the mobs it serves, never filed under one mob's id. A restart reads
//! what was applied, and a launch whose options carry an older revision, or
//! none, cannot bring back a row a later apply removed: the applied
//! declaration stands. An apply at a lower revision is refused, and so is
//! the applied revision with other content.
//!
//! Each applied row has a generation: the revision at which its authority
//! was last declared (its id, its two mobs, who may offer, who accepts, and
//! where the other mob is). An order records
//! the pair id and the generation it was decided under, and every later
//! check compares both, so a pair id declared again for other parties
//! inherits no order of the earlier row. A change of what a row discloses,
//! or of its label, keeps the generation: it changes no party.
//!
//! A row the host removes, or declares again with other parties, is not
//! dropped at once. It stays as a withdrawn row ([`PairState::Withdrawn`])
//! that admits nothing, until the exchange has ended every order still open
//! under it on both sides and settles it
//! ([`WorkOrderExchange::settle_withdrawn`]). That is how a revocation
//! applied on one host reaches the other. A settled row leaves the table,
//! and the stored document keeps, for its pair id, the highest generation
//! of the pair that was settled: one settled entry for a pair id, which the
//! next launch hands to the lifecycle machine with the table. A settled row
//! is shown in no read and admits nothing. The entries are bounded by the
//! pair ids that were ever settled, not by the number of settles.
//!
//! Which rows are in force and at which generation, what a declaration is
//! against the applied table, the steps of an apply and of a settle, which
//! seats an apply marked and which use a row admits are decided by the
//! exchange's lifecycle machine ([`meerkat::WorkExchangeLifecycle`]). The
//! owner here ([`WorkOrderExchange`]) reads and writes the record, hands
//! the machine what it read and answers what the machine answered.
//!
//! Each applied row also keeps its binding: the incarnation of each mob it
//! was first used with. A mob destroyed and created again under the same id
//! is another mob; a row bound to the first is not the second's until the
//! host declares the row's authority again.
//!
//! # Members
//!
//! A row names members by the host's names for them, and this module holds
//! no fact of a member beyond that name. Every comparison of a row's member
//! with a bound party goes through one type, [`ExchangeMember`]. Whether
//! anything more than the name is compared is not decided here. If it is,
//! it is a fact of the row's binding ([`ExchangeBinding`]), beside the mob
//! incarnation, and not of the declared member: the declared member is part
//! of a row's authority and of what the host declared, and neither changes
//! with what a row is bound to at use.
//!
//! A row keeps the text its host wrote for a member, and every read shows
//! that text. A mob seats a member under a member id, which is the member's
//! name only where the name has the shape of one. So where a row's
//! ACCEPTOR meets the mob's members, its text is read as an offer's
//! acceptor is ([`crate::member_comms_id::work_order_acceptor_member_id`]):
//! a member's name by the name rule, a member id as written. The acceptor's
//! seat is read so, for an apply and for the host's read
//! ([`declared_seat_now`]), and a new offer, which knows its acceptor by
//! the member id in its key, is answered under both texts that name that
//! member ([`WorkOrderExchange::offer_facts`]). A row that names its
//! acceptor by the member's name therefore holds the member as a row that
//! names it by its member id does. The members a row lets offer, and the
//! acceptor's key the carrier writes for an order from another mob, are
//! read as written: there a name that is no member id names no member.
//!
//! # What this module does not do
//!
//! It carries no order and decides none. It is the table the exchange asks.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use meerkat::{
    WorkExchangeAuthority, WorkExchangeDeclaration, WorkExchangeDeclarationVerdict,
    WorkExchangeDeclaredRow, WorkExchangeGraphReading, WorkExchangeId, WorkExchangeLaunchAnswer,
    WorkExchangeLaunchRefusal, WorkExchangeLaunchStanding, WorkExchangeLifecycle,
    WorkExchangeLifecycleRefusal, WorkExchangeMember, WorkExchangeOfferAnswer, WorkExchangeOutcome,
    WorkExchangeRecord, WorkExchangeRecordAnswer, WorkExchangeRecordRead, WorkExchangeRowAnswer,
    WorkExchangeRowKey, WorkExchangeRowOfferers, WorkExchangeRowRoute, WorkExchangeRowUse,
    WorkExchangeRowUseAnswer, WorkExchangeSeatMark, WorkExchangeSeatsRead, WorkExchangeTableAnswer,
    WorkExchangeTableRow, WorkExchangeTableStanding, WorkExchangeWriteEnd, WorkMemberSeat,
};
use meerkat_core::service::MobIncarnationId;
use serde::{Deserialize, Serialize};

use crate::runtime::{PersistentMetadataStore, RecordRetention};

/// At most this many rows in one declaration.
pub const MAX_EXCHANGE_PAIRS: usize = 256;

/// At most this many withdrawn rows may stand once an apply has put a new
/// row in force. A removal is never refused, so more may stand after one.
pub const MAX_WITHDRAWN_UNDER_A_NEW_PAIR: usize = MAX_EXCHANGE_PAIRS;

/// At most this many rows in one applied declaration, in force and
/// withdrawn: the rows a declaration may hold and the withdrawn rows that
/// may stand under them.
pub const MAX_APPLIED_ROWS: usize = MAX_EXCHANGE_PAIRS + MAX_WITHDRAWN_UNDER_A_NEW_PAIR;

/// At most this many bytes in a pair id, a label, a mob id, a member name
/// and a gateway name.
pub const MAX_EXCHANGE_NAME_BYTES: usize = 200;

/// The realm document the applied declaration is kept in.
pub(crate) const APPLIED_DECLARATION_DOCUMENT: &str = "work-order-exchange/applied";

/// The format of the stored document. A release reads only the formats it
/// knows: another one leaves the exchange with no row in force, and is left
/// as it is. Within a format it knows, a release reads only the members it
/// knows: a document with any other member is treated the same way. The
/// document holds the applied revision and the rows; it holds no digest of
/// the declaration.
const APPLIED_DOCUMENT_FORMAT: u32 = 1;

/// The spelling of "every member of the mob" in `offerer_members`.
const EVERY_MEMBER: &str = "*";

/// A field of an offer the offering side may disclose to the other mob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DisclosedField {
    /// The order's title.
    Title,
    /// The order's description.
    Description,
    /// The order's terms.
    Terms,
}

impl DisclosedField {
    /// Every field, which is what a row without `disclose` allows.
    fn all() -> BTreeSet<Self> {
        [Self::Title, Self::Description, Self::Terms]
            .into_iter()
            .collect()
    }
}

/// A member a row names: the one reference to a member this module holds.
///
/// It is the host's name for the member and nothing else. A fact that is
/// bound at use belongs to the row's
/// [`ExchangeBinding`], not here: this type is part of what the host
/// declared, so of a row's authority and of the rows two declarations of
/// one revision are compared by.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ExchangeMember {
    name: String,
}

impl ExchangeMember {
    /// The host's name for the member.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether `party` is this member. For this module's rows only: the
    /// one place a row's member is compared with a bound party there.
    #[cfg(test)]
    fn admits(&self, party: ExchangeParty<'_>) -> bool {
        self.name == party.member
    }
}

/// The party the runtime bound a caller to: a mob and a member of it. The
/// lookups of a stored table take this and nothing a caller supplied. For
/// this module's rows only.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExchangeParty<'a> {
    mob: &'a str,
    member: &'a str,
}

#[cfg(test)]
impl<'a> ExchangeParty<'a> {
    /// The party `member` of `mob`, as the runtime bound it.
    #[must_use]
    pub fn bound(mob: &'a str, member: &'a str) -> Self {
        Self { mob, member }
    }
}

/// Who may offer under a row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExchangeOfferers {
    /// These members of the offering mob.
    Members {
        /// The members.
        members: BTreeSet<ExchangeMember>,
    },
    /// Every member of the offering mob.
    EveryMember,
    /// The pair itself: the offering mob is another gateway's, and this host
    /// cannot know its members.
    ThePair,
}

/// Where the other mob of a row is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExchangeRoute {
    /// Both mobs are mobs of this host.
    SameHost,
    /// The accepting mob is another gateway's: the contact this host dials.
    ToGateway {
        /// The contact's name.
        contact: String,
    },
    /// The offering mob is another gateway's: the label of the control grant
    /// that admits its gateway.
    FromGateway {
        /// The grant's label.
        grant: String,
    },
}

/// One declared direction of exchange.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ExchangePair {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    offerer_mob: String,
    offerers: ExchangeOfferers,
    acceptor_mob: String,
    acceptor_member: ExchangeMember,
    route: ExchangeRoute,
    disclose: BTreeSet<DisclosedField>,
}

impl ExchangePair {
    /// The pair's id: the only name of the row an agent or an envelope uses.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// What the host calls the acceptor, in plain words.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// The offering mob's id.
    #[must_use]
    pub fn offerer_mob(&self) -> &str {
        &self.offerer_mob
    }

    /// Who may offer.
    #[must_use]
    pub fn offerers(&self) -> &ExchangeOfferers {
        &self.offerers
    }

    /// The accepting mob's id.
    #[must_use]
    pub fn acceptor_mob(&self) -> &str {
        &self.acceptor_mob
    }

    /// The one member that may accept.
    #[must_use]
    pub fn acceptor_member(&self) -> &ExchangeMember {
        &self.acceptor_member
    }

    /// Where the other mob is.
    #[must_use]
    pub fn routing(&self) -> &ExchangeRoute {
        &self.route
    }

    /// Whether this release serves the row: both its mobs are mobs of this
    /// host. A row whose other mob is another gateway's is read and
    /// tabled, and no order crosses gateways: the host's owner applies no
    /// declaration that holds one.
    #[must_use]
    pub fn served(&self) -> bool {
        self.route == ExchangeRoute::SameHost
    }

    /// The fields of an offer the offering side may disclose.
    #[must_use]
    pub fn disclose(&self) -> &BTreeSet<DisclosedField> {
        &self.disclose
    }

    /// Whether the mob of `side` is another gateway's: the accepting mob of
    /// a row that goes to a gateway, the offering mob of a row that comes
    /// from one. This host runs no incarnation of such a mob.
    fn side_is_another_gateways(&self, side: ExchangeSide) -> bool {
        matches!(
            (&self.route, side),
            (ExchangeRoute::ToGateway { .. }, ExchangeSide::Acceptor)
                | (ExchangeRoute::FromGateway { .. }, ExchangeSide::Offerer)
        )
    }

    /// Whether `party` may offer under this row from this host: the offering
    /// mob is this host's, it is the party's, and the row names the party's
    /// member or every member.
    ///
    /// By the mob's id and the member's name only; see
    /// [`AppliedExchangeDeclaration::offered_by`] for what this does not
    /// check. For this module's rows only.
    #[cfg(test)]
    fn offered_by(&self, party: ExchangeParty<'_>) -> bool {
        if self.offerer_mob != party.mob {
            return false;
        }
        match &self.offerers {
            ExchangeOfferers::Members { members } => {
                members.iter().any(|member| member.admits(party))
            }
            ExchangeOfferers::EveryMember => true,
            ExchangeOfferers::ThePair => false,
        }
    }
}

/// Why a declaration document is not a declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExchangeDeclarationError {
    /// The text is not the document: bad TOML, a key this release does not
    /// know, a value of the wrong type, a disclosed field it does not know.
    Parse(String),
    /// The document holds no `[work_order_exchange]` section.
    MissingSection,
    /// The revision is 0. Revisions start at 1.
    ZeroRevision,
    /// More rows than [`MAX_EXCHANGE_PAIRS`].
    TooManyPairs {
        /// How many the document holds.
        pairs: usize,
    },
    /// Two rows share an id.
    DuplicatePair {
        /// The id.
        id: String,
    },
    /// A field of a row is empty, too long, or holds a control character.
    InvalidName {
        /// The row's id.
        pair: String,
        /// The key.
        field: &'static str,
    },
    /// A row's id holds a character other than an ASCII letter, a digit,
    /// `.`, `_` or `-`: the pair id is the exchange id an order carries.
    InvalidPairId {
        /// The row's id.
        pair: String,
    },
    /// A row names one mob on both sides. Work inside one mob needs no
    /// declaration.
    SameMob {
        /// The row's id.
        pair: String,
    },
    /// A row names both `to_gateway` and `from_gateway`.
    BothGateways {
        /// The row's id.
        pair: String,
    },
    /// A row whose offering mob is this host's names no offerer.
    MissingOfferers {
        /// The row's id.
        pair: String,
    },
    /// A row whose offering mob is another gateway's names offerers: this
    /// host cannot know another host's members.
    OfferersOfAnotherGateway {
        /// The row's id.
        pair: String,
    },
    /// `offerer_members` names every member and a member.
    EveryMemberAndNames {
        /// The row's id.
        pair: String,
    },
}

impl std::fmt::Display for ExchangeDeclarationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(detail) => write!(
                f,
                "the work order exchange declaration does not parse: {detail}"
            ),
            Self::MissingSection => f.write_str(
                "the work order exchange declaration holds no [work_order_exchange] section",
            ),
            Self::ZeroRevision => {
                f.write_str("work_order_exchange.revision is 0: revisions start at 1")
            }
            Self::TooManyPairs { pairs } => write!(
                f,
                "the work order exchange declaration holds {pairs} pairs; at most \
                 {MAX_EXCHANGE_PAIRS}"
            ),
            Self::DuplicatePair { id } => write!(
                f,
                "two pairs of the work order exchange declaration have the id {id:?}"
            ),
            Self::InvalidName { pair, field } => write!(
                f,
                "pair {pair:?}: {field} must be 1 to {MAX_EXCHANGE_NAME_BYTES} bytes without \
                 control characters"
            ),
            Self::InvalidPairId { pair } => write!(
                f,
                "pair {pair:?}: id may hold only ASCII letters, digits, \".\", \"_\" and \"-\""
            ),
            Self::SameMob { pair } => write!(
                f,
                "pair {pair:?} names one mob on both sides; an exchange is between two mobs"
            ),
            Self::BothGateways { pair } => write!(
                f,
                "pair {pair:?} names to_gateway and from_gateway; a row has one direction"
            ),
            Self::MissingOfferers { pair } => write!(
                f,
                "pair {pair:?} names no offerer_members; name them, or [\"*\"] for every member"
            ),
            Self::OfferersOfAnotherGateway { pair } => write!(
                f,
                "pair {pair:?} names offerer_members and from_gateway; the members of another \
                 gateway's mob are not this host's to name"
            ),
            Self::EveryMemberAndNames { pair } => write!(
                f,
                "pair {pair:?}: offerer_members names \"*\" and a member; name one or the other"
            ),
        }
    }
}

impl std::error::Error for ExchangeDeclarationError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclarationDocument {
    work_order_exchange: Option<DeclarationSection>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclarationSection {
    revision: u64,
    #[serde(default)]
    pair: Vec<PairRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairRow {
    id: String,
    #[serde(default)]
    label: Option<String>,
    offerer_mob: String,
    #[serde(default)]
    offerer_members: Option<Vec<String>>,
    acceptor_mob: String,
    acceptor_member: String,
    #[serde(default)]
    to_gateway: Option<String>,
    #[serde(default)]
    from_gateway: Option<String>,
    #[serde(default)]
    disclose: Option<Vec<DisclosedField>>,
}

/// Whether `value` is a name a row may hold.
fn is_a_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_EXCHANGE_NAME_BYTES
        && !value.chars().any(char::is_control)
}

/// Whether `c` may stand in a pair id. The pair id is the exchange id an
/// order carries, and Core's exchange id admits ASCII letters, digits, `.`,
/// `_` and `-`.
const fn is_a_pair_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

impl PairRow {
    fn into_pair(self) -> Result<ExchangePair, ExchangeDeclarationError> {
        let pair = self.id.clone();
        let named = |field: &'static str, value: &str| {
            if is_a_name(value) {
                Ok(())
            } else {
                Err(ExchangeDeclarationError::InvalidName {
                    pair: pair.clone(),
                    field,
                })
            }
        };
        named("id", &self.id)?;
        if !self.id.chars().all(is_a_pair_id_char) {
            return Err(ExchangeDeclarationError::InvalidPairId { pair });
        }
        named("offerer_mob", &self.offerer_mob)?;
        named("acceptor_mob", &self.acceptor_mob)?;
        named("acceptor_member", &self.acceptor_member)?;
        if let Some(label) = self.label.as_deref() {
            named("label", label)?;
        }
        if self.offerer_mob == self.acceptor_mob {
            return Err(ExchangeDeclarationError::SameMob { pair });
        }
        let route = match (self.to_gateway, self.from_gateway) {
            (Some(_), Some(_)) => return Err(ExchangeDeclarationError::BothGateways { pair }),
            (Some(contact), None) => {
                named("to_gateway", &contact)?;
                ExchangeRoute::ToGateway { contact }
            }
            (None, Some(grant)) => {
                named("from_gateway", &grant)?;
                ExchangeRoute::FromGateway { grant }
            }
            (None, None) => ExchangeRoute::SameHost,
        };
        let inbound = matches!(route, ExchangeRoute::FromGateway { .. });
        let offerers = match (self.offerer_members, inbound) {
            (Some(_), true) => {
                return Err(ExchangeDeclarationError::OfferersOfAnotherGateway { pair });
            }
            (None, true) => ExchangeOfferers::ThePair,
            (None, false) => return Err(ExchangeDeclarationError::MissingOfferers { pair }),
            (Some(names), false) => {
                if names.is_empty() {
                    return Err(ExchangeDeclarationError::MissingOfferers { pair });
                }
                if names.iter().any(|name| name == EVERY_MEMBER) {
                    if names.len() > 1 {
                        return Err(ExchangeDeclarationError::EveryMemberAndNames { pair });
                    }
                    ExchangeOfferers::EveryMember
                } else {
                    for name in &names {
                        named("offerer_members", name)?;
                    }
                    ExchangeOfferers::Members {
                        members: names
                            .into_iter()
                            .map(|name| ExchangeMember { name })
                            .collect(),
                    }
                }
            }
        };
        Ok(ExchangePair {
            id: self.id,
            label: self.label,
            offerer_mob: self.offerer_mob,
            offerers,
            acceptor_mob: self.acceptor_mob,
            acceptor_member: ExchangeMember {
                name: self.acceptor_member,
            },
            route,
            disclose: self
                .disclose
                .map_or_else(DisclosedField::all, |fields| fields.into_iter().collect()),
        })
    }
}

impl ExchangePair {
    /// This row as the document row a host would write for it: what the
    /// parser reads. A row the parser made comes back from the parser
    /// unchanged; a row it would not make is refused by it or comes back as
    /// another row.
    fn document_row(&self) -> PairRow {
        let (to_gateway, from_gateway) = match &self.route {
            ExchangeRoute::SameHost => (None, None),
            ExchangeRoute::ToGateway { contact } => (Some(contact.clone()), None),
            ExchangeRoute::FromGateway { grant } => (None, Some(grant.clone())),
        };
        PairRow {
            id: self.id.clone(),
            label: self.label.clone(),
            offerer_mob: self.offerer_mob.clone(),
            offerer_members: match &self.offerers {
                ExchangeOfferers::Members { members } => {
                    Some(members.iter().map(|member| member.name.clone()).collect())
                }
                ExchangeOfferers::EveryMember => Some(vec![EVERY_MEMBER.to_string()]),
                ExchangeOfferers::ThePair => None,
            },
            acceptor_mob: self.acceptor_mob.clone(),
            acceptor_member: self.acceptor_member.name.clone(),
            to_gateway,
            from_gateway,
            disclose: Some(self.disclose.iter().copied().collect()),
        }
    }
}

/// A declaration as the host wrote it: a revision and its rows, by id.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExchangeDeclaration {
    revision: u64,
    pairs: Vec<ExchangePair>,
}

impl ExchangeDeclaration {
    /// Read a declaration document.
    ///
    /// # Errors
    /// [`ExchangeDeclarationError`]: the text is no declaration. Nothing of a
    /// refused document is used.
    pub fn from_toml(text: &str) -> Result<Self, ExchangeDeclarationError> {
        let document: DeclarationDocument = toml::from_str(text)
            .map_err(|error| ExchangeDeclarationError::Parse(error.message().to_string()))?;
        let section = document
            .work_order_exchange
            .ok_or(ExchangeDeclarationError::MissingSection)?;
        Self::from_rows(section.revision, section.pair)
    }

    /// The rules of a declaration, over its rows as the document holds them:
    /// the one place they are checked. The document's parser passes the rows
    /// it read; the stored form's read passes the rows in force it holds,
    /// each as the document row a host would write for it.
    fn from_rows(revision: u64, rows: Vec<PairRow>) -> Result<Self, ExchangeDeclarationError> {
        if revision == 0 {
            return Err(ExchangeDeclarationError::ZeroRevision);
        }
        if rows.len() > MAX_EXCHANGE_PAIRS {
            return Err(ExchangeDeclarationError::TooManyPairs { pairs: rows.len() });
        }
        let mut pairs = Vec::with_capacity(rows.len());
        let mut ids = BTreeSet::new();
        for row in rows {
            let pair = row.into_pair()?;
            if !ids.insert(pair.id.clone()) {
                return Err(ExchangeDeclarationError::DuplicatePair { id: pair.id });
            }
            pairs.push(pair);
        }
        pairs.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(Self { revision, pairs })
    }

    /// The declaration's revision.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Its rows, by id. Two declarations of one revision are the same
    /// declaration exactly when these rows are equal as typed values: the
    /// revision is not part of the comparison, nor the order the host wrote
    /// the rows in. No digest of a declaration is computed or kept.
    #[must_use]
    // Nothing outside this module's rows calls it yet.
    #[allow(dead_code)]
    pub fn pairs(&self) -> &[ExchangePair] {
        &self.pairs
    }

    /// The refusal of this declaration where it holds a row this release
    /// does not serve ([`ExchangePair::served`]): it names the first such
    /// row in the declaration's order (by id). `None` where every row is
    /// between two mobs of this host. The one place a declaration is
    /// judged for its routes: the apply, the launch's taking of its
    /// options, and the check a gateway makes before it builds anything
    /// all ask here.
    #[must_use]
    pub fn route_not_served(&self) -> Option<ExchangeApplyRefusal> {
        self.pairs.iter().find(|pair| !pair.served()).map(|pair| {
            ExchangeApplyRefusal::RouteNotServed {
                pair: pair.id.clone(),
            }
        })
    }
}

/// A side of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExchangeSide {
    /// The offering mob.
    Offerer,
    /// The accepting mob.
    Acceptor,
}

/// The mob incarnations a row was first used with. `None` on a side that was
/// not used yet, or whose mob is another gateway's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ExchangeBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    offerer_mob: Option<MobIncarnationId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    acceptor_mob: Option<MobIncarnationId>,
}

impl ExchangeBinding {
    /// The incarnation `side` is bound to.
    #[must_use]
    pub fn of(&self, side: ExchangeSide) -> Option<MobIncarnationId> {
        match side {
            ExchangeSide::Offerer => self.offerer_mob,
            ExchangeSide::Acceptor => self.acceptor_mob,
        }
    }
}

/// A row is bound to another incarnation of the mob its side names: the mob
/// was destroyed and created again under the same id. The row is the first
/// mob's until the host declares its authority again. For this module's
/// rows only.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExchangeIncarnationChanged {
    /// The side.
    pub side: ExchangeSide,
    /// The incarnation the row is bound to.
    pub bound: MobIncarnationId,
}

/// Why a side of a row was not bound. For this module's rows only.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExchangeBindRefusal {
    /// The row is bound to another incarnation of the mob the side names.
    IncarnationChanged(ExchangeIncarnationChanged),
    /// The side's mob is another gateway's: this host runs no incarnation
    /// of it and binds none.
    AnotherGateways {
        /// The side.
        side: ExchangeSide,
    },
}

/// How an applied row stands in the table: in force, or withdrawn. It
/// is a fact of the table, kept in the record. Whether a row in force
/// admits a use also needs the run to have declared the table
/// ([`ExchangeView::declared_in_this_run`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PairState {
    /// The row stands in the applied table. Orders are exchanged under it
    /// in a run that declared the table; a run that did not reads the row
    /// in this state and admits nothing under it.
    InForce,
    /// The host withdrew the row: the declaration of `revision` no longer
    /// holds it, or holds its id with other parties. It admits nothing. It
    /// stays until every order still open under it is ended on both sides.
    Withdrawn {
        /// The revision that withdrew it.
        revision: u64,
    },
}

/// One applied row: the row, its generation, its binding and its state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AppliedExchangePair {
    pair: ExchangePair,
    generation: u64,
    #[serde(default)]
    bound: ExchangeBinding,
    state: PairState,
}

impl AppliedExchangePair {
    /// The row.
    #[must_use]
    pub fn pair(&self) -> &ExchangePair {
        &self.pair
    }

    /// The revision at which the row's authority was last declared. An
    /// order records it with the pair's id as the authority it was decided
    /// under, and every later check compares both.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The mob incarnations the row is bound to. For this module's rows
    /// only: no product code binds a side.
    #[cfg(test)]
    #[must_use]
    pub fn bound(&self) -> ExchangeBinding {
        self.bound
    }

    /// Whether the row admits orders.
    #[must_use]
    pub fn state(&self) -> PairState {
        self.state
    }

    fn in_force(&self) -> bool {
        self.state == PairState::InForce
    }
}

/// Why an apply was refused. Nothing changed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExchangeApplyRefusal {
    /// The declaration's revision is lower than the applied one.
    Rollback {
        /// The applied revision.
        applied: u64,
    },
    /// The declaration has the applied revision and other content.
    Conflict {
        /// The revision.
        revision: u64,
    },
    /// The declaration puts a new row in force while more withdrawn rows
    /// than [`MAX_WITHDRAWN_UNDER_A_NEW_PAIR`] would stand after it. A
    /// declaration that only removes rows is never refused this way. A row
    /// declared again with other parties is a new row, so under the cap the
    /// host's way to revoke is to remove the row whole.
    TooManyWithdrawn {
        /// The withdrawn rows that would stand.
        withdrawn: usize,
    },
    /// The declaration holds a row whose other mob is another gateway's
    /// (`to_gateway` or `from_gateway`). This release serves no such row:
    /// no order crosses gateways. The host's owner refuses the declaration
    /// whole, at an apply before it reads its record and at a launch
    /// before it judges the declaration against the applied one, and
    /// names the first such row in the declaration's order.
    RouteNotServed {
        /// The pair's id.
        pair: String,
    },
}

impl std::fmt::Display for ExchangeApplyRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rollback { applied } => write!(
                f,
                "the work order exchange declaration is older than the applied revision {applied}"
            ),
            Self::Conflict { revision } => write!(
                f,
                "revision {revision} of the work order exchange declaration is applied with \
                 other content"
            ),
            Self::TooManyWithdrawn { withdrawn } => write!(
                f,
                "the work order exchange declaration puts a pair in force while {withdrawn} \
                 withdrawn pairs would stand; at most {MAX_WITHDRAWN_UNDER_A_NEW_PAIR}"
            ),
            // The words name the refusal's kind: a launch has no other
            // form for it than this text.
            Self::RouteNotServed { pair } => write!(
                f,
                "route_not_served: the work order exchange declaration holds the pair {pair}, \
                 whose other mob is another gateway's; this release serves no such pair, and \
                 nothing of the declaration is applied"
            ),
        }
    }
}

/// What an apply did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExchangeApplyOutcome {
    /// The declaration is now the applied one.
    Applied,
    /// It already was: the same revision with the same content.
    Unchanged,
}

/// The applied declaration: the rows in force, and the withdrawn rows whose
/// orders are not all ended yet. Its rows stand by id, then by generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AppliedExchangeDeclaration {
    revision: u64,
    pairs: Vec<AppliedExchangePair>,
}

impl AppliedExchangeDeclaration {
    /// The applied revision.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Every applied row, in force or withdrawn, by id and then generation.
    #[must_use]
    pub fn pairs(&self) -> &[AppliedExchangePair] {
        &self.pairs
    }

    /// The rows that admit orders.
    pub fn in_force(&self) -> impl Iterator<Item = &AppliedExchangePair> {
        self.pairs.iter().filter(|row| row.in_force())
    }

    /// The withdrawn rows: each still has orders the exchange owes an end.
    pub fn withdrawn(&self) -> impl Iterator<Item = &AppliedExchangePair> {
        self.pairs.iter().filter(|row| !row.in_force())
    }

    #[cfg(test)]
    fn in_force_row(&self, pair: &str) -> Option<&AppliedExchangePair> {
        self.in_force().find(|row| row.pair.id == pair)
    }

    /// The table a stored document holds, as this release's read of the
    /// stored form gives it. For rows of the exchange's doors that show a
    /// table a development build stored: it reads a stored table and is no
    /// answer of the exchange.
    ///
    /// # Errors
    /// The read's own refusal, in its words.
    #[cfg(test)]
    pub(crate) fn read_stored_in_tests(document: &str) -> Result<Self, String> {
        decode(document)
    }

    /// The row an order's recorded authority names: the pair id and the
    /// generation the order was decided under. `None` when the declaration
    /// holds no such row any more, in force or withdrawn: a pair id declared
    /// again is another generation and answers for none of the earlier
    /// row's orders. For this module's rows only: it reads a stored table
    /// and is no answer of the exchange.
    #[cfg(test)]
    #[must_use]
    pub fn row(&self, pair: &str, generation: u64) -> Option<&AppliedExchangePair> {
        self.pairs
            .iter()
            .find(|row| row.pair.id == pair && row.generation == generation)
    }

    /// The rows in force that `party` may offer under from this host. For
    /// this module's rows only: it reads a stored table and is no answer of
    /// the exchange, which asks its lifecycle machine.
    ///
    /// This is the declaration's answer alone: it matches the mob by its id
    /// and the member by its name. It does NOT check that the mob is the
    /// incarnation the row is bound to, and it does NOT check that the mob
    /// was created by the host. A mob destroyed and created again under the
    /// same id matches here, and so does a mob a member created under a
    /// declared id. A row found here and not bound ([`Self::bind`]) is not
    /// an admission.
    #[cfg(test)]
    pub fn offered_by<'a>(
        &'a self,
        party: ExchangeParty<'a>,
    ) -> impl Iterator<Item = &'a AppliedExchangePair> {
        self.in_force()
            .filter(move |row| row.pair.offered_by(party))
    }

    /// The row `pair` among the rows `party` may offer under. A pair id of a
    /// row that is another member's or another mob's, or that is withdrawn,
    /// answers as an id no row has. For this module's rows only: it reads a
    /// stored table and is no answer of the exchange.
    ///
    /// Like [`Self::offered_by`], it skips the incarnation check and the
    /// host-created check.
    #[cfg(test)]
    #[must_use]
    pub fn offer_through<'a>(
        &'a self,
        party: ExchangeParty<'a>,
        pair: &str,
    ) -> Option<&'a AppliedExchangePair> {
        self.offered_by(party).find(|row| row.pair.id == pair)
    }

    /// The row `pair` in force whose offering mob is the gateway the control
    /// grant `grant` admits. For this module's rows only: it reads a stored
    /// table and is no answer of the exchange.
    #[cfg(test)]
    #[must_use]
    pub fn offered_from_gateway(&self, grant: &str, pair: &str) -> Option<&AppliedExchangePair> {
        self.in_force_row(pair).filter(|row| {
            matches!(
                &row.pair.route,
                ExchangeRoute::FromGateway { grant: declared } if declared == grant
            )
        })
    }

    /// Bind `side` of the row `pair` in force to `incarnation`, the
    /// incarnation of the mob that side names, read from the mob that is
    /// being used. `Ok(true)` when the row was bound now, `Ok(false)` when
    /// it already was bound to this incarnation or no such row is in force.
    /// For this module's rows only: it changes a table held in a row and
    /// is no step of the exchange, whose owner binds no side.
    ///
    /// # Errors
    /// [`ExchangeBindRefusal`]: the row is bound to another incarnation, or
    /// the side's mob is another gateway's.
    #[cfg(test)]
    pub fn bind(
        &mut self,
        pair: &str,
        side: ExchangeSide,
        incarnation: MobIncarnationId,
    ) -> Result<bool, ExchangeBindRefusal> {
        let Some(row) = self
            .pairs
            .iter_mut()
            .find(|row| row.in_force() && row.pair.id == pair)
        else {
            return Ok(false);
        };
        if row.pair.side_is_another_gateways(side) {
            return Err(ExchangeBindRefusal::AnotherGateways { side });
        }
        let slot = match side {
            ExchangeSide::Offerer => &mut row.bound.offerer_mob,
            ExchangeSide::Acceptor => &mut row.bound.acceptor_mob,
        };
        match *slot {
            None => {
                *slot = Some(incarnation);
                Ok(true)
            }
            Some(bound) if bound == incarnation => Ok(false),
            Some(bound) => Err(ExchangeBindRefusal::IncarnationChanged(
                ExchangeIncarnationChanged { side, bound },
            )),
        }
    }

    /// Whether this table is one a parse and an apply of this release make.
    /// The stored form's read asks it of what it read: the record is not
    /// trusted for what only its writer checked.
    ///
    /// The rows in force are the declaration they are: as document rows they
    /// pass through the one validation the parser uses, and they must be the
    /// rows it makes. A withdrawn row passes the parser's check of a row.
    /// Beside them, what only an apply makes: the rows stand in strictly
    /// increasing order of pair id and then generation, and of the rows of
    /// one pair id only the last may be in force; a generation is from 1 to
    /// the applied revision; a row is withdrawn after its generation, no
    /// later than the applied revision and no later than the generation of
    /// the next row of its pair id; at most [`MAX_APPLIED_ROWS`] rows stand,
    /// in force and withdrawn; and no row holds an incarnation on a side
    /// whose mob is another gateway's.
    fn check_rules(&self) -> Result<(), String> {
        if self.pairs.len() > MAX_APPLIED_ROWS {
            return Err(format!(
                "the stored declaration holds {} rows; at most {MAX_APPLIED_ROWS} stand, in force \
                 and withdrawn",
                self.pairs.len()
            ));
        }
        let unordered = self
            .pairs
            .iter()
            .zip(self.pairs.iter().skip(1))
            .position(|(row, next)| {
                (row.pair.id.as_str(), row.generation) >= (next.pair.id.as_str(), next.generation)
            });
        if let Some(index) = unordered {
            return Err(format!(
                "the stored declaration's rows do not stand by id and then by generation (rows \
                 {} and {})",
                index + 1,
                index + 2
            ));
        }
        let rules = |error: ExchangeDeclarationError| {
            format!("the stored declaration does not hold the table's rules: {error}")
        };
        let not_made = |pair: &ExchangePair| {
            format!(
                "the stored declaration holds a row the declaration's rules do not make (pair \
                 {:?})",
                pair.id
            )
        };
        let declared = ExchangeDeclaration::from_rows(
            self.revision,
            self.in_force().map(|row| row.pair.document_row()).collect(),
        )
        .map_err(rules)?;
        for (row, made) in self.in_force().zip(&declared.pairs) {
            if &row.pair != made {
                return Err(not_made(&row.pair));
            }
        }
        for row in self.withdrawn() {
            let made = row.pair.document_row().into_pair().map_err(rules)?;
            if made != row.pair {
                return Err(not_made(&row.pair));
            }
        }
        for row in &self.pairs {
            if row.generation == 0 || row.generation > self.revision {
                return Err(format!(
                    "the stored declaration holds a row whose generation is not from 1 to the \
                     applied revision (pair {:?}, generation {})",
                    row.pair.id, row.generation
                ));
            }
            let withdrawn_at = match row.state {
                PairState::Withdrawn { revision } => Some(revision),
                PairState::InForce => None,
            };
            if withdrawn_at
                .is_some_and(|revision| revision <= row.generation || revision > self.revision)
            {
                return Err(format!(
                    "the stored declaration holds a row withdrawn at a revision that is not \
                     after its generation and up to the applied revision (pair {:?}, generation \
                     {})",
                    row.pair.id, row.generation
                ));
            }
            for side in [ExchangeSide::Offerer, ExchangeSide::Acceptor] {
                if row.bound.of(side).is_some() && row.pair.side_is_another_gateways(side) {
                    return Err(format!(
                        "the stored declaration holds a binding on a side whose mob is another \
                         gateway's (pair {:?}, generation {}, the {} side)",
                        row.pair.id,
                        row.generation,
                        match side {
                            ExchangeSide::Offerer => "offering",
                            ExchangeSide::Acceptor => "accepting",
                        }
                    ));
                }
            }
        }
        for (row, next) in self.pairs.iter().zip(self.pairs.iter().skip(1)) {
            if row.pair.id == next.pair.id && row.in_force() {
                return Err(format!(
                    "the stored declaration holds a row in force that is not the last \
                     generation of its pair id (pair {:?}, generations {} and {})",
                    row.pair.id, row.generation, next.generation
                ));
            }
            let withdrawn_above_the_next = row.pair.id == next.pair.id
                && matches!(
                    row.state,
                    PairState::Withdrawn { revision } if revision > next.generation
                );
            if withdrawn_above_the_next {
                return Err(format!(
                    "the stored declaration holds a row withdrawn at a revision above the \
                     generation of the next row of its pair id (pair {:?}, generations {} and \
                     {})",
                    row.pair.id, row.generation, next.generation
                ));
            }
        }
        Ok(())
    }
}

/// A settled entry as the stored document keeps it: a pair id and the
/// HIGHEST generation of that pair whose withdrawn row was settled (every
/// order under it ended on both sides). One entry stands for a pair id: a
/// settle of a higher generation of the pair raises it. It is no row of
/// the table: it admits nothing and is shown in no read. The document
/// keeps it so that the exchange's lifecycle machine, which holds the
/// settled entries of a record it read, is handed them again by the next
/// launch. Every generation of the pair at or below the entry is settled
/// or still stands withdrawn in the table.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct SettledRow {
    pair: String,
    generation: u64,
}

#[derive(Serialize, Deserialize)]
struct StoredDeclaration {
    format: u32,
    #[serde(flatten)]
    applied: AppliedExchangeDeclaration,
    /// The settled entries, by pair id, one for a pair id. The member is
    /// absent where no row was settled, never an empty list: a document
    /// that holds no settled entry is the document this release wrote
    /// before any row was settled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    settled: Vec<SettledRow>,
}

/// What a stored document holds: the applied table and the settled rows
/// beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredRecord {
    applied: AppliedExchangeDeclaration,
    settled: Vec<SettledRow>,
}

/// What a stored document holds that this release does not write, with its
/// place.
enum NotWritten {
    /// A member this release does not know.
    Member(String),
    /// A null where this release writes no member.
    Null(String),
    /// An element of a list past the ones this release writes for it.
    Element(String),
    /// A value of another kind than the one this release writes there.
    Kind(String),
}

impl std::fmt::Display for NotWritten {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Member(place) => write!(f, "a member this release does not know ({place})"),
            Self::Null(place) => {
                write!(f, "a null where this release writes no member ({place})")
            }
            Self::Element(place) => write!(f, "an element this release does not write ({place})"),
            Self::Kind(place) => {
                write!(f, "a value of a kind this release does not write ({place})")
            }
        }
    }
}

/// The first thing in `document` that `written` does not hold, where
/// `written` is what this release writes for what it read from `document`:
/// a member, or a null where this release writes none; an element of a list
/// past the ones written, which the read dropped (an element given twice);
/// or a value of another kind than the written one (a struct given as the
/// list of its members' values). A member the document leaves out is not
/// one.
fn not_written(
    document: &serde_json::Value,
    written: &serde_json::Value,
    place: &str,
) -> Option<NotWritten> {
    match (document, written) {
        (serde_json::Value::Object(document), serde_json::Value::Object(written)) => {
            document.iter().find_map(|(name, value)| {
                let place = if place.is_empty() {
                    name.clone()
                } else {
                    format!("{place}.{name}")
                };
                match written.get(name) {
                    None if value.is_null() => Some(NotWritten::Null(place)),
                    None => Some(NotWritten::Member(place)),
                    Some(written) => not_written(value, written, &place),
                }
            })
        }
        (serde_json::Value::Array(document), serde_json::Value::Array(written)) => document
            .iter()
            .zip(written)
            .enumerate()
            .find_map(|(index, (value, written))| {
                not_written(value, written, &format!("{place}[{index}]"))
            })
            .or_else(|| {
                (document.len() > written.len())
                    .then(|| NotWritten::Element(format!("{place}[{}]", written.len())))
            }),
        (serde_json::Value::Object(_) | serde_json::Value::Array(_), _)
        | (_, serde_json::Value::Object(_) | serde_json::Value::Array(_)) => {
            Some(NotWritten::Kind(place.to_string()))
        }
        _ => None,
    }
}

/// The stored document of `applied` with the settled rows `settled` beside
/// it.
fn encode_record(
    applied: &AppliedExchangeDeclaration,
    settled: &[SettledRow],
) -> Result<String, String> {
    serde_json::to_string(&StoredDeclaration {
        format: APPLIED_DOCUMENT_FORMAT,
        applied: applied.clone(),
        settled: settled.to_vec(),
    })
    .map_err(|error| error.to_string())
}

/// The stored document of `applied` with no settled row beside it. For
/// this module's rows only: the owner writes a document through
/// [`encode_record`].
#[cfg(test)]
fn encode(applied: &AppliedExchangeDeclaration) -> Result<String, String> {
    encode_record(applied, &[])
}

/// The applied declaration a stored document holds, without the settled
/// rows beside it. For this module's rows only: the owner reads a document
/// through [`decode_record`].
#[cfg(test)]
fn decode(document: &str) -> Result<AppliedExchangeDeclaration, String> {
    decode_record(document).map(|stored| stored.applied)
}

/// Whether `settled` is a list of settled entries this release writes
/// beside the table `applied`: ONE entry for a pair id, the entries in
/// strictly increasing order of pair id; each names a pair id of the
/// exchange's alphabet and a generation from 1 to the applied revision;
/// and none stands at the generation of a row the table holds for that
/// pair, in force or withdrawn. An entry is the highest generation of its
/// pair that was settled, so two entries for one pair id are no form this
/// release writes. It is a first check: the exchange's lifecycle judges the
/// same of the record it is handed.
fn check_settled(
    applied: &AppliedExchangeDeclaration,
    settled: &[SettledRow],
) -> Result<(), String> {
    let unordered = settled
        .iter()
        .zip(settled.iter().skip(1))
        .position(|(row, next)| row.pair >= next.pair);
    if let Some(index) = unordered {
        return Err(format!(
            "the stored declaration's settled entries do not stand by pair id, one for a pair \
             id (settled entries {} and {})",
            index + 1,
            index + 2
        ));
    }
    for row in settled {
        pair_id(&row.pair).map_err(|error| {
            format!("the stored declaration holds a settled entry under no pair id: {error}")
        })?;
        if row.generation == 0 || row.generation > applied.revision {
            return Err(format!(
                "the stored declaration holds a settled entry whose generation is not from 1 to \
                 the applied revision (pair {:?}, generation {})",
                row.pair, row.generation
            ));
        }
        let stands = applied
            .pairs
            .iter()
            .any(|standing| standing.pair.id == row.pair && standing.generation == row.generation);
        if stands {
            return Err(format!(
                "the stored declaration holds a settled entry at the generation of a row of its \
                 table (pair {:?}, generation {})",
                row.pair, row.generation
            ));
        }
    }
    Ok(())
}

/// The applied declaration a stored document holds, with the settled rows
/// beside it.
///
/// The stored form refuses a member this release does not know, as the
/// declaration document refuses a key it does not know: what such a member
/// means is unknown, so the document is not read as if it were not there.
/// It refuses, each in its own words, a list with an element past the ones
/// this release writes for it, a value of another kind than the one this
/// release writes in its place, and a null where this release writes no
/// member: none is a form this release wrote. A member it does not know
/// keeps its words unless its value is null. And what it read must be a
/// table this release's own rules make (`check_rules`), with settled rows
/// this release writes beside it ([`check_settled`]): the record is not
/// trusted for what only its writer checked.
/// No later release can add a member an earlier one reads past: under the
/// same format number this check refuses the document, and under another
/// format number the earlier release does not read the format at all.
/// Either way the earlier release holds no pair in force and leaves the
/// document as it is.
fn decode_record(document: &str) -> Result<StoredRecord, String> {
    let read =
        serde_json::from_str::<serde_json::Value>(document).map_err(|error| error.to_string())?;
    let format = read.get("format").and_then(serde_json::Value::as_u64);
    if format != Some(u64::from(APPLIED_DOCUMENT_FORMAT)) {
        return Err(format!(
            "the stored declaration has format {format:?}; this release reads format \
             {APPLIED_DOCUMENT_FORMAT}"
        ));
    }
    let stored =
        serde_json::from_str::<StoredDeclaration>(document).map_err(|error| error.to_string())?;
    let written = serde_json::to_value(&stored).map_err(|error| error.to_string())?;
    if let Some(held) = not_written(&read, &written, "") {
        return Err(format!("the stored declaration holds {held}"));
    }
    stored.applied.check_rules()?;
    check_settled(&stored.applied, &stored.settled)?;
    Ok(StoredRecord {
        applied: stored.applied,
        settled: stored.settled,
    })
}

/// What the owner keeps beside a row of the exchange's lifecycle machine, by
/// the row's pair id and generation: what the row discloses and its label,
/// which are no part of its authority, and the mob incarnations the stored
/// row is bound to. The machine holds none of it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct RowBeside {
    label: Option<String>,
    disclose: BTreeSet<DisclosedField>,
    bound: ExchangeBinding,
}

/// The rows' content beside the machine's table, by pair id and generation.
type Beside = BTreeMap<(String, u64), RowBeside>;

/// The pair id of a row as the machine takes it. A declared row's id passed
/// the parser's check of a pair id; one the order types refuse is no row
/// the machine can hold.
fn pair_id(id: &str) -> Result<WorkExchangeId, String> {
    WorkExchangeId::new(id).map_err(|error| format!("no pair id of an order: {id:?} ({error})"))
}

/// The authority of a declared row, as the machine takes it.
fn authority_of(pair: &ExchangePair) -> Result<WorkExchangeAuthority, String> {
    let offerers = match &pair.offerers {
        ExchangeOfferers::Members { members } => WorkExchangeRowOfferers::Members(
            members.iter().map(|member| member.name.clone()).collect(),
        ),
        ExchangeOfferers::EveryMember => WorkExchangeRowOfferers::EveryMember,
        ExchangeOfferers::ThePair => WorkExchangeRowOfferers::ThePair,
    };
    let route = match &pair.route {
        ExchangeRoute::SameHost => WorkExchangeRowRoute::SameHost,
        ExchangeRoute::ToGateway { contact } => WorkExchangeRowRoute::ToGateway {
            contact: contact.clone(),
        },
        ExchangeRoute::FromGateway { grant } => WorkExchangeRowRoute::FromGateway {
            grant: grant.clone(),
        },
    };
    Ok(WorkExchangeAuthority::new(
        pair_id(&pair.id)?,
        pair.offerer_mob.clone(),
        offerers,
        pair.acceptor_mob.clone(),
        pair.acceptor_member.name.clone(),
        route,
    ))
}

/// The declared row an authority of the machine's table and the content
/// kept beside it make. An error for a value of the machine's that this
/// release does not know: such a row is not shown as something it is not.
fn pair_of(authority: &WorkExchangeAuthority, beside: &RowBeside) -> Result<ExchangePair, String> {
    let offerers = match &authority.offerers {
        WorkExchangeRowOfferers::Members(members) => ExchangeOfferers::Members {
            members: members
                .iter()
                .map(|name| ExchangeMember { name: name.clone() })
                .collect(),
        },
        WorkExchangeRowOfferers::EveryMember => ExchangeOfferers::EveryMember,
        WorkExchangeRowOfferers::ThePair => ExchangeOfferers::ThePair,
        other => return Err(format!("offerers this release does not know: {other:?}")),
    };
    let route = match &authority.route {
        WorkExchangeRowRoute::SameHost => ExchangeRoute::SameHost,
        WorkExchangeRowRoute::ToGateway { contact } => ExchangeRoute::ToGateway {
            contact: contact.clone(),
        },
        WorkExchangeRowRoute::FromGateway { grant } => ExchangeRoute::FromGateway {
            grant: grant.clone(),
        },
        other => return Err(format!("a route this release does not know: {other:?}")),
    };
    Ok(ExchangePair {
        id: authority.pair.as_str().to_string(),
        label: beside.label.clone(),
        offerer_mob: authority.offering_mob.clone(),
        offerers,
        acceptor_mob: authority.accepting_mob.clone(),
        acceptor_member: ExchangeMember {
            name: authority.acceptor.clone(),
        },
        route,
        disclose: beside.disclose.clone(),
    })
}

/// What the owner read of the record, as the machine takes it, with the
/// content kept beside its rows. `decoded` is the stored document as this
/// release's decoder read it: `Ok(None)` no document; an error a document
/// it does not read or, at the open only, a store that did not answer.
fn record_read_of(
    decoded: &Result<Option<StoredRecord>, String>,
) -> Result<(WorkExchangeRecordRead, Beside), String> {
    let stored = match decoded {
        Ok(Some(stored)) => stored,
        Ok(None) => return Ok((WorkExchangeRecordRead::NoDocument, Beside::new())),
        Err(_) => return Ok((WorkExchangeRecordRead::Unreadable, Beside::new())),
    };
    let applied = &stored.applied;
    let mut rows = Vec::with_capacity(applied.pairs.len());
    let mut beside = Beside::new();
    for row in &applied.pairs {
        let standing = match row.state {
            PairState::InForce => WorkExchangeTableStanding::InForce,
            PairState::Withdrawn { revision } => {
                WorkExchangeTableStanding::Withdrawn { at: revision }
            }
        };
        rows.push(WorkExchangeTableRow::new(
            authority_of(&row.pair)?,
            row.generation,
            standing,
        ));
        beside.insert(
            (row.pair.id.clone(), row.generation),
            RowBeside {
                label: row.pair.label.clone(),
                disclose: row.pair.disclose.clone(),
                bound: row.bound,
            },
        );
    }
    // The settled rows the document keeps are handed in as it holds them.
    let settled = stored
        .settled
        .iter()
        .map(|row| Ok(WorkExchangeRowKey::new(pair_id(&row.pair)?, row.generation)))
        .collect::<Result<Vec<_>, String>>()?;
    Ok((
        WorkExchangeRecordRead::Document(WorkExchangeRecord::new(applied.revision, rows, settled)),
        beside,
    ))
}

/// The applied table as the owner shows and stores it: the machine's record
/// with the content kept beside its rows, by pair id and then generation.
/// `None` while no declaration is applied.
fn applied_of(
    record: &WorkExchangeRecord,
    beside: &Beside,
) -> Result<Option<AppliedExchangeDeclaration>, String> {
    if record.revision == 0 {
        return Ok(None);
    }
    let mut pairs = Vec::with_capacity(record.rows.len());
    for row in &record.rows {
        let key = (row.authority.pair.as_str().to_string(), row.generation);
        let content = beside
            .get(&key)
            .ok_or_else(|| format!("no content is kept beside the row {key:?}"))?;
        let state = match row.standing {
            WorkExchangeTableStanding::InForce => PairState::InForce,
            WorkExchangeTableStanding::Withdrawn { at } => PairState::Withdrawn { revision: at },
            other => return Err(format!("a standing this release does not know: {other:?}")),
        };
        pairs.push(AppliedExchangePair {
            pair: pair_of(&row.authority, content)?,
            generation: row.generation,
            bound: content.bound,
            state,
        });
    }
    pairs.sort_by(|a, b| {
        (a.pair.id.as_str(), a.generation).cmp(&(b.pair.id.as_str(), b.generation))
    });
    Ok(Some(AppliedExchangeDeclaration {
        revision: record.revision,
        pairs,
    }))
}

/// `declaration` as the machine takes it, over the table `record` with the
/// content `beside` its rows: each declared row states whether it discloses
/// and is labelled as the pair's row in force is. It is made after the
/// record's read: the content compared is the record's.
fn declaration_of(
    declaration: &ExchangeDeclaration,
    record: &WorkExchangeRecord,
    beside: &Beside,
) -> Result<WorkExchangeDeclaration, String> {
    let mut rows = Vec::with_capacity(declaration.pairs.len());
    for pair in &declaration.pairs {
        let in_force = record.rows.iter().find(|row| {
            row.authority.pair.as_str() == pair.id
                && matches!(row.standing, WorkExchangeTableStanding::InForce)
        });
        let same_content = in_force
            .and_then(|row| beside.get(&(pair.id.clone(), row.generation)))
            .is_some_and(|content| {
                content.label == pair.label && content.disclose == pair.disclose
            });
        rows.push(WorkExchangeDeclaredRow::new(
            authority_of(pair)?,
            same_content,
        ));
    }
    WorkExchangeDeclaration::new(declaration.revision, rows).map_err(|fault| fault.to_string())
}

/// The content beside the rows of `written`, the record a step of
/// `declaration` leaves: the row in force of every declared pair (kept at
/// its generation or put in force at the declaration's revision) takes the
/// declaration's content and keeps what it was bound to; every other row
/// keeps what it has; the content of a row `written` does not hold is not
/// kept.
fn beside_after(
    declaration: &ExchangeDeclaration,
    written: &WorkExchangeRecord,
    earlier: &Beside,
) -> Beside {
    let mut beside = Beside::new();
    for row in &written.rows {
        let key = (row.authority.pair.as_str().to_string(), row.generation);
        let kept = earlier.get(&key).cloned().unwrap_or_default();
        let declared = if matches!(row.standing, WorkExchangeTableStanding::InForce) {
            declaration.pairs.iter().find(|pair| pair.id == key.0)
        } else {
            None
        };
        let content = match declared {
            Some(pair) => RowBeside {
                label: pair.label.clone(),
                disclose: pair.disclose.clone(),
                bound: kept.bound,
            },
            None => kept,
        };
        beside.insert(key, content);
    }
    beside
}

/// The stored document of the record `to_write` with the content `beside`
/// its rows: the table, and the settled entries by pair id. The entries
/// are taken as the lifecycle states them, one for a pair id (its highest
/// settled generation), and only put in the document's order. A list this
/// release would not read back ([`check_settled`]) is not written: the
/// document is not made, and the write it was for is known not to have
/// written.
fn document_of(to_write: &WorkExchangeRecord, beside: &Beside) -> Result<String, String> {
    let applied = applied_of(to_write, beside)?
        .ok_or_else(|| "the record to write holds no revision".to_string())?;
    let mut settled: Vec<SettledRow> = to_write
        .settled
        .iter()
        .map(|key| {
            let (pair, generation) = shown_key(key);
            SettledRow { pair, generation }
        })
        .collect();
    settled.sort();
    check_settled(&applied, &settled)?;
    encode_record(&applied, &settled)
}

/// A seat as the machine takes it.
fn seat_of(seat: MemberSeat) -> WorkMemberSeat {
    WorkMemberSeat::new(seat.mob_incarnation, seat.member_generation)
}

/// A seat the machine answers, as the owner shows it.
fn member_seat_of(seat: WorkMemberSeat) -> MemberSeat {
    MemberSeat {
        mob_incarnation: seat.mob_incarnation,
        member_generation: seat.member_generation,
    }
}

/// A row's pair id and generation, as the owner shows them.
fn shown_key(key: &WorkExchangeRowKey) -> (String, u64) {
    (key.pair.as_str().to_string(), key.generation)
}

/// The seats an apply read, as the machine takes them. Only a member that
/// was seated is handed in. A mob has a number where the number of its
/// latest begin was read at the seat read; a member of a mob with none is
/// handed in and is pinned by no step.
fn seats_read_of(read: &SeatsRead) -> WorkExchangeSeatsRead {
    let marks = |seen: &[(String, String, SeatNow)]| {
        seen.iter()
            .filter_map(|(mob, member, now)| match now {
                SeatNow::Seated(seat) => Some(WorkExchangeSeatMark::new(
                    WorkExchangeMember::new(mob.clone(), member.clone()),
                    seat_of(*seat),
                )),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let accepting = marks(&read.members);
    let offering = marks(&read.offerers);
    WorkExchangeSeatsRead::new(accepting, offering, read.begins.clone())
}

/// Why a pin was not handed to the machine.
enum PinNotMade {
    /// The host's mob set was busy: the number of this mob's latest begin
    /// was not read at the pin.
    SetBusy(String),
    /// The lookup made no reading.
    NotAsked,
}

/// The first mob of `mobs` whose number was not read because the host's
/// mob set was busy.
fn busy_among(mobs: &[String], reads: &[BeginRead]) -> Option<String> {
    mobs.iter()
        .zip(reads)
        .find(|(_, read)| **read == BeginRead::SetBusy)
        .map(|(mob, _)| mob.clone())
}

/// Hand the machine the pin of the seats `seats`, with the number of each
/// mob's latest begin now: the numbers are read again, for every mob that
/// had one at the seat read, and held still while `pin` gives the machine
/// its step, so nothing of those mobs begins between the comparison of the
/// two numbers and the pin. A mob the mob set holds no record for any more
/// has no number now, and the machine pins no seat of it.
///
/// The pin is made whole or not at all. Where the mob set is busy and the
/// number of one of those mobs is not read, `pin` is not run and the
/// machine is given no step: an apply never answers that it pinned while
/// the seats of a mob it read were left out. What the apply then answers,
/// and what stays owed, is its caller's.
///
/// Synchronous: it is called inside the owner's blocking section, under
/// the owner's guard, and waits for nothing.
fn pinned_while_begins_held<T>(
    lookup: &dyn SeatLookup,
    seats: &WorkExchangeSeatsRead,
    pin: impl FnOnce(&BTreeMap<String, u64>) -> T,
) -> Result<T, PinNotMade> {
    let mobs: Vec<String> = seats.loads_at_read.keys().cloned().collect();
    let mut pin = Some(pin);
    let mut ended = Err(PinNotMade::NotAsked);
    lookup.while_begins_held(&mobs, &mut |reads| {
        let Some(pin) = pin.take() else {
            return;
        };
        ended = match busy_among(&mobs, reads) {
            Some(mob) => Err(PinNotMade::SetBusy(mob)),
            None => Ok(pin(&begin_numbers(&mobs, reads))),
        };
    });
    ended
}

/// What became of the launch's declaration, as the owner shows it. A value
/// this release does not know is shown as nothing applied.
fn launch_of(standing: WorkExchangeLaunchStanding) -> LaunchDeclaration {
    match standing {
        WorkExchangeLaunchStanding::Absent => LaunchDeclaration::Absent,
        WorkExchangeLaunchStanding::Applied => LaunchDeclaration::Applied,
        WorkExchangeLaunchStanding::SameAsApplied => LaunchDeclaration::SameAsApplied,
        WorkExchangeLaunchStanding::OlderThanApplied => LaunchDeclaration::OlderThanApplied,
        WorkExchangeLaunchStanding::ConflictsWithApplied => LaunchDeclaration::ConflictsWithApplied,
        WorkExchangeLaunchStanding::TooManyWithdrawn => LaunchDeclaration::TooManyWithdrawn,
        WorkExchangeLaunchStanding::NotAppliedByACandidate => {
            LaunchDeclaration::NotAppliedByACandidate
        }
        _ => LaunchDeclaration::NotApplied,
    }
}

/// What became of the declaration the launch's options carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LaunchDeclaration {
    /// The launch's options carried none: what was applied before is kept
    /// and admits nothing in this run until an operator's apply in it.
    Absent,
    /// It was applied at this launch.
    Applied,
    /// It is the applied declaration: the same revision, the same content.
    SameAsApplied,
    /// It is older than the applied declaration, which stands.
    OlderThanApplied,
    /// It has the applied revision and other content; the applied
    /// declaration stands.
    ConflictsWithApplied,
    /// It would put a pair in force over more withdrawn pairs than may
    /// stand under one; the applied declaration stands.
    TooManyWithdrawn,
    /// The launch is a candidate, which applies nothing; what was applied
    /// before stands.
    NotAppliedByACandidate,
    /// The stored declaration could not be read, so nothing was applied
    /// over it.
    NotApplied,
}

/// Why an apply did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExchangeApplyError {
    /// Refused: an older revision, or the applied one with other content.
    Refused(ExchangeApplyRefusal),
    /// The stored declaration cannot be read by this release, so nothing is
    /// applied over it.
    Unreadable(String),
    /// The launch is a candidate: it applies nothing.
    CandidateLaunch,
    /// The host's records keep no realm document, so a declaration applied
    /// at run time would be gone at the next launch and the launch's own
    /// would be back. Such a host declares at launch only.
    RecordsKeepNothing,
    /// The declaration could not be recorded; or it is the applied one
    /// already, this apply wrote nothing, and its seats were not pinned
    /// because the exchange's lifecycle did not take the step. Nothing
    /// changed, and nothing is owed by this answer.
    NotRecorded(String),
    /// The record was written with an outcome that is not known: it may
    /// hold what was written. The rows the apply changes or removes are
    /// pending and answer unknown until a declaration is applied again,
    /// which reads the record first. An apply whose record's write, or
    /// whose swap after it, ended so always leaves its declaration owed:
    /// the carrier's next pass applies it again. The same error is given
    /// where the owner's task ended without an answer; what is owed then
    /// is the lifecycle's to say (the declaration is owed where the task
    /// ended inside its write). A settle answers it for its own write,
    /// which owes no apply.
    OutcomeNotKnown {
        /// The pending rows, by pair id and generation.
        pending: Vec<(String, u64)>,
        /// What the record answered.
        detail: String,
    },
    /// The seat of a member the declaration names, or of a member of a mob
    /// whose every member a row lets offer, could not be read: the
    /// member's mob could not answer for it. Nothing was marked, written
    /// or pinned, and the seats an earlier apply pinned stand. The same
    /// declaration can be applied again.
    SeatsNotKnown {
        /// The member's mob, by id.
        mob: String,
        /// The member, by name.
        member: String,
    },
    /// The number of the latest begin of a mob the declaration names was
    /// not read: the host's mob set was admitting something at that
    /// moment. It is a fact of the mob, and no member's seat was read, so
    /// it names the mob and no member. Met in front of the seats: nothing
    /// was marked, written or pinned, and the seats an earlier apply
    /// pinned stand. Met at the pin of an apply that writes nothing: the
    /// same. The same declaration can be applied again.
    BeginsNotRead {
        /// The mob, by id.
        mob: String,
    },
}

impl std::fmt::Display for ExchangeApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(refusal) => refusal.fmt(f),
            Self::Unreadable(detail) => write!(
                f,
                "the stored work order exchange declaration cannot be read, and nothing is \
                 applied over it: {detail}"
            ),
            Self::CandidateLaunch => {
                f.write_str("a candidate launch applies no work order exchange declaration")
            }
            Self::RecordsKeepNothing => f.write_str(
                "this host's records keep no realm document, so a work order exchange \
                 declaration applied at run time would not be kept; declare it at launch",
            ),
            Self::NotRecorded(detail) => write!(
                f,
                "the work order exchange declaration could not be recorded, and nothing \
                 changed: {detail}"
            ),
            Self::OutcomeNotKnown { pending, detail } => write!(
                f,
                "the work order exchange declaration's record was written with an outcome that \
                 is not known ({detail}); {} pairs are pending and answer unknown until a \
                 declaration is applied again",
                pending.len()
            ),
            Self::SeatsNotKnown { mob, member } => write!(
                f,
                "the seat of the member {member} of the mob {mob} could not be read, so the work \
                 order exchange declaration marked nobody and nothing changed; apply it again"
            ),
            Self::BeginsNotRead { mob } => write!(
                f,
                "the host's mob set was busy and the latest begin of the mob {mob} was not \
                 read, so the work order exchange declaration pinned nobody and nothing \
                 changed; apply it again"
            ),
        }
    }
}

impl std::error::Error for ExchangeApplyError {}

/// What a read of the exchange answers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExchangeView {
    /// The applied declaration. `None`: no row is in force.
    pub applied: Option<AppliedExchangeDeclaration>,
    /// The rows an apply marked and has not swapped, by pair id and
    /// generation. Each is shown as pending: never as withdrawn before the
    /// swap and never as in force after the mark. The read carries the
    /// marks beside the table: a row's state keeps its two values, and
    /// nothing of a mark is ever stored.
    pub pending: Vec<(String, u64)>,
    /// Why the stored declaration is not in force, when it could not be
    /// read.
    pub unreadable: Option<String>,
    /// How long the applied declaration is kept. `None`: for the life of
    /// this owner only, and only the launch declares.
    pub retention: Option<RecordRetention>,
    /// What became of the launch's declaration.
    pub launch: LaunchDeclaration,
    /// Whether this run declared the applied table: the launch's
    /// declaration stands as the applied one, or an operator's apply
    /// answered in this run at the revision the table stands at. A row in
    /// force admits a use only then; a table an earlier run applied is kept
    /// and listed, and reads `false` here until this run declares it, and
    /// so does a table read later at another revision than the one an
    /// apply of this run answered at. It is the one fact of a read that
    /// tells a row listed in force that admits uses from one that does
    /// not. The view an apply answers with always carries `true`: it is
    /// taken after the apply's last step, and an apply that answers has
    /// declared the table in this run.
    pub declared_in_this_run: bool,
}

/// What the check answers for one row, by pair id and generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PairAnswer {
    /// The row is in force in the applied declaration.
    InForce {
        /// The applied revision.
        revision: u64,
    },
    /// The row is withdrawn, was never declared, or stands at another
    /// generation; or no row is in force to this launch at all: it is a
    /// candidate, its stored declaration could not be read, or this run
    /// did not declare the table.
    NotInForce,
    /// The owner has not decided.
    Unknown(PairUnknown),
}

/// Why the owner cannot say whether a row is in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PairUnknown {
    /// An apply marked the row and has not swapped: its record is being
    /// written, or was written with an outcome that is not known.
    Pending,
    /// The exchange's lifecycle did not answer the question: nothing was
    /// read of the row. Never "in force", and not "not in force" either.
    NotAnswered,
}

/// Who may offer under a row the host carries orders under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CarriedOfferers {
    /// The members of the offering mob the row names.
    Named(Vec<String>),
    /// Every member of the offering mob.
    EveryMember,
}

impl CarriedOfferers {
    /// Whether the member the offering mob holds under `name` may offer.
    #[must_use]
    pub fn admits(&self, name: &str) -> bool {
        match self {
            Self::Named(names) => names.iter().any(|named| named == name),
            Self::EveryMember => true,
        }
    }
}

/// One row in force between two mobs of this host, as the host carries
/// orders under it ([`WorkOrderExchange::carried_rows`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarriedRow {
    /// The pair's id: the exchange an order names.
    pub pair: String,
    /// What the host calls the pair's acceptor, in plain words, where its
    /// declaration says.
    pub label: Option<String>,
    /// The generation the row's authority was last declared at.
    pub generation: u64,
    /// The offering mob.
    pub offerer_mob: String,
    /// Who of it may offer: the members the row names, or every member.
    pub offerers: CarriedOfferers,
    /// The accepting mob.
    pub acceptor_mob: String,
    /// The member of it that accepts.
    pub acceptor: String,
    /// The fields of an offer the row lets the offering side disclose to
    /// the accepting mob. Nothing else of an offer crosses.
    pub disclose: BTreeSet<DisclosedField>,
}

/// A member's seat: the incarnation of its mob and the member's own
/// generation within it. The two values a work order pins for a mob member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MemberSeat {
    /// The incarnation of the mob.
    pub mob_incarnation: MobIncarnationId,
    /// The member's generation within that incarnation.
    pub member_generation: u64,
}

/// What the host answers when the commit of a new offer asks how the
/// offer's acceptor stands under the declaration, in this load of the
/// acceptor's mob. The answers are the exchange's lifecycle machine's:
/// three it reads from what it holds, and "not known" for a state that
/// passes. An owner that cannot tell, in a state that stands until an
/// operator acts, answers [`OfferAnswer::NotApplied`]: a standing state
/// never says to ask again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OfferAnswer {
    /// No row in force of the declaration names the member as its
    /// acceptor, by a table that was read. A withdrawn row names nobody for
    /// a new offer.
    NotDeclared,
    /// A row in force that stood at the latest apply's pin names the
    /// member, that apply, made in this load of its mob, pinned this
    /// seat for it, and this run declared the table that stands.
    AppliedInThisLoad(MemberSeat),
    /// A row names the member and no such apply stands (a row put in force
    /// after the latest pin was pinned by nobody, whatever mark the member
    /// keeps from an earlier row); or the owner cannot tell, in a state
    /// that stands until an operator acts: the stored declaration could
    /// not be read, or the launch is a candidate.
    NotApplied,
    /// The owner has not decided. An apply that newly names a member of
    /// the asked member's mob as an acceptor is inside its record's write:
    /// then it is the answer for every name of that mob alike, declared or
    /// not, and for no name of another mob, and it ends with the write. Or
    /// a write of no known outcome may have named the asked member: then
    /// it is the answer for that member alone, until the record is read
    /// again. Or the member's seat is pinned and this run did not declare
    /// the table that stands: the record was read at another revision (a
    /// lost write had stored) and no apply of this run has answered at it;
    /// it ends with the apply that answers there. Or an apply of this run
    /// is still owed and no apply pinned the member, in whatever mob: the
    /// owner's reading of the lifecycle's facts beside its answer, which
    /// ends with the carrier's next pass that applies. A member an earlier
    /// apply pinned under a table this run declared keeps its pin and its
    /// offers while an apply is owed. It is also the answer where the
    /// lifecycle did not answer the question.
    NotKnown,
}

/// One observation of the exchange. Both reference answers include Core's
/// judgement of the current load. Keep the original pins until the handoff
/// has chosen a reference, including when a roster read is needed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OfferFacts {
    pub(crate) by_id: OfferAnswer,
    pub(crate) by_name: OfferAnswer,
    pub(crate) apply_owed: bool,
}

mod offer_handoff {
    use super::{OfferAnswer, OfferFacts};
    use meerkat_machine_dsl::machine;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Reference {
        NotDeclared,
        Applied,
        NotApplied,
        NotKnown,
    }

    impl From<OfferAnswer> for Reference {
        fn from(answer: OfferAnswer) -> Self {
            match answer {
                OfferAnswer::NotDeclared => Self::NotDeclared,
                OfferAnswer::AppliedInThisLoad(_) => Self::Applied,
                OfferAnswer::NotApplied => Self::NotApplied,
                OfferAnswer::NotKnown => Self::NotKnown,
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Eligibility {
        ExchangeOnly,
        Eligible,
        Private,
        Unavailable,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Selection {
        ById,
        ByName,
        NotApplied,
        NotKnown,
    }

    machine! {
        machine OfferHandoffMachine {
            version: 1,
            rust: "meerkat_meta" / "offer_handoff",
            state { lifecycle_phase: OfferPhase, }
            init(Ready) {}
            terminal [Answered]
            phase OfferPhase { Ready, Answered, }
            input OfferInput {
                Observe {
                    by_id: Enum<Reference>,
                    by_name: Enum<Reference>,
                    equal: bool,
                    apply_owed: bool,
                    eligible: Enum<Eligibility>,
                },
            }
            effect OfferEffect { Answer { selection: Enum<Selection> }, }
            disposition Answer => local seam SurfaceResultAlignment,

            // An owed apply can supply a missing pin. It cannot reconcile
            // two different seats or displace an existing, consistent pin.
            helper select_reference(
                by_id: Enum<Reference>, by_name: Enum<Reference>,
                equal: bool, apply_owed: bool, eligible: Enum<Eligibility>
            ) -> Enum<Selection> {
                if eligible == Eligibility::Unavailable || by_id == Reference::NotKnown || by_name == Reference::NotKnown {
                    Selection::NotKnown
                } else {
                    if by_id == Reference::NotApplied || by_name == Reference::NotApplied {
                        if apply_owed { Selection::NotKnown } else { Selection::NotApplied }
                    } else {
                        if (by_id == Reference::Applied && by_name == Reference::Applied && !equal)
                            || (eligible == Eligibility::Private && (by_id == Reference::Applied || by_name == Reference::Applied))
                        {
                            Selection::NotApplied
                        } else {
                            if by_name == Reference::Applied { Selection::ByName } else { Selection::ById }
                        }
                    }
                }
            }

            transition AnswerOffer {
                on input Observe { by_id, by_name, equal, apply_owed, eligible }
                guard { self.lifecycle_phase == Phase::Ready }
                to Answered
                emit Answer { selection: select_reference(by_id, by_name, equal, apply_owed, eligible) }
            }
        }
    }

    impl OfferFacts {
        /// For exchange reads and the hold of a member whose seat the mob
        /// checks at commit, only the standing of the declaration is asked.
        pub(super) fn standing(self) -> OfferAnswer {
            self.answer(Eligibility::ExchangeOnly)
        }

        pub(crate) fn for_party(self, eligible: Option<bool>) -> OfferAnswer {
            self.answer(match eligible {
                Some(true) => Eligibility::Eligible,
                Some(false) => Eligibility::Private,
                None => Eligibility::Unavailable,
            })
        }

        fn answer(self, eligible: Eligibility) -> OfferAnswer {
            let input = OfferInput::Observe {
                by_id: self.by_id.into(),
                by_name: self.by_name.into(),
                equal: self.by_id == self.by_name,
                apply_owed: self.apply_owed,
                eligible,
            };
            let Ok(step) = OfferHandoffMachineAuthority::new().apply(input) else {
                tracing::error!("the exchange handoff refused an offer observation");
                return OfferAnswer::NotKnown;
            };
            match step.into_effects().as_slice() {
                [OfferEffect::Answer { selection }] => match selection {
                    Selection::ById => self.by_id,
                    Selection::ByName => self.by_name,
                    Selection::NotApplied => OfferAnswer::NotApplied,
                    Selection::NotKnown => OfferAnswer::NotKnown,
                },
                _ => {
                    tracing::error!("the exchange handoff did not give one answer");
                    OfferAnswer::NotKnown
                }
            }
        }
    }
}

/// What the runtime says of a declared member when an apply asks for its
/// seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SeatNow {
    /// The member's mob is loaded and seats the member as active in this
    /// one seat.
    Seated(MemberSeat),
    /// The member's mob is not loaded. An apply loads no mob.
    MobNotLoaded,
    /// The mob is loaded and the member has no one live seat in it: the
    /// mob holds no member under the name, or holds one it seats as active
    /// no more (its retirement is under way).
    NoLiveSeat,
    /// The mob is loaded and seats the member as active, and the member is
    /// private to a person. Such a member is no party of an exchange: no
    /// apply marks its seat, so it takes no offer across and makes none.
    PrivateToAPerson,
    /// The mob is loaded and seats the member as active, and the mob could
    /// not answer whether the member is private to a person: that read was
    /// not made. "Not known", never "no live seat": an apply that meets it
    /// marks nobody and writes nothing
    /// ([`ExchangeApplyError::SeatsNotKnown`]), and the host's read says
    /// that the seat is not known.
    NotKnown,
}

/// A read of the members a mob seats that was not made: the mob could not
/// answer for one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatReadFailed {
    /// The member the mob could not answer for, by the name the mob holds
    /// it under.
    pub member: String,
}

/// Where an apply reads the seat a declared member has now, and where the
/// host's read asks whether a seat an apply marked is still the member's.
#[async_trait::async_trait]
pub trait SeatLookup: Send + Sync {
    /// The seat `mob` seats `member` in as active now, by the same read
    /// as [`Self::seats_of`]: a member whose retirement is under way has
    /// no live seat, though its mob still holds it. A member private to a
    /// person is answered as that, whatever seat it holds, and a member
    /// the mob seats and could not answer for is answered "not known"
    /// ([`SeatNow::NotKnown`]). It loads nothing.
    async fn seat_now(&self, mob: &str, member: &str) -> SeatNow;

    /// The members `mob` seats as active now, each by the name the mob
    /// holds it under and with the seat it acts from. A member whose
    /// retirement is under way is not among them, and neither is one that
    /// is not seated yet, nor one that is private to a person; a temporary
    /// helper the mob seats is. None where the mob is not loaded: it loads
    /// nothing.
    ///
    /// # Errors
    /// [`SeatReadFailed`], with the member, where the mob could not answer
    /// for a member it seats as active: the read of the mob's members was
    /// not made, and it names none of them.
    async fn seats_of(&self, mob: &str) -> Result<Vec<(String, MemberSeat)>, SeatReadFailed>;

    /// Read the number of the latest begin of each mob of `mobs` (a load,
    /// a create, whatever the host's mob set counts as a begin of the mob)
    /// and run `under` once with the readings, in the order of `mobs`,
    /// while every number that was read is held still: no mob of the host
    /// begins anything until `under` returns. It never waits and loads
    /// nothing, and `under` must not wait either: it is synchronous code.
    /// Two equal numbers of one mob, read in one process, say that nothing
    /// of the mob began between the two readings.
    fn while_begins_held(&self, mobs: &[String], under: &mut dyn FnMut(&[BeginRead]));
}

/// What a read of the number of a mob's latest begin answered
/// ([`SeatLookup::while_begins_held`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeginRead {
    /// The number, held still while the reading's closure runs.
    Held(u64),
    /// The host's mob set is admitting something, or an admission waits
    /// its turn: nothing was read and nothing is held.
    SetBusy,
    /// No record of the host's mob set holds a number for the mob.
    NoRecord,
}

/// The numbers `reads` hold for `mobs`, by the mob's id: a mob whose
/// number was not read has none.
fn begin_numbers(mobs: &[String], reads: &[BeginRead]) -> BTreeMap<String, u64> {
    mobs.iter()
        .zip(reads)
        .filter_map(|(mob, read)| match read {
            BeginRead::Held(number) => Some((mob.clone(), *number)),
            BeginRead::SetBusy | BeginRead::NoRecord => None,
        })
        .collect()
}

/// A test lookup under which no mob is loaded.
#[cfg(test)]
struct NoSeats;

#[cfg(test)]
#[async_trait::async_trait]
impl SeatLookup for NoSeats {
    async fn seat_now(&self, _mob: &str, _member: &str) -> SeatNow {
        SeatNow::MobNotLoaded
    }

    async fn seats_of(&self, _mob: &str) -> Result<Vec<(String, MemberSeat)>, SeatReadFailed> {
        Ok(Vec::new())
    }

    fn while_begins_held(&self, mobs: &[String], under: &mut dyn FnMut(&[BeginRead])) {
        under(&vec![BeginRead::NoRecord; mobs.len()]);
    }
}

/// How a member that a row names stands in this load. For a member a row
/// names as its acceptor it is what an offer to the member would be
/// answered, from the one function that answers the offer's commit
/// ([`WorkOrderExchange::offer_facts`]): the read and the door say one
/// thing of a member. For a member that may offer it is the seat an apply
/// marked for it, and "not known" while an apply of this run is still
/// owed. It is no reading of the member's seat: a pin is of one seat and
/// is kept until the next apply or the next load of the member's mob, so a
/// reader that shows it asks the member's mob whether that seat is the
/// member's seat now ([`SeatLookup::seat_now`]), and where that reading
/// could not be made it shows the member's standing as not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemberStanding {
    /// An apply made in this load pinned this seat. The member may hold it
    /// no more.
    Pinned(MemberSeat),
    /// No apply made in this load of the member's mob pinned a seat for it.
    NotPinned,
    /// The exchange does not know: an offer to the member would be told to
    /// ask again ([`OfferAnswer::NotKnown`]). An apply that names a new
    /// acceptor in the member's mob is inside its record's write; or an
    /// apply of this run is still owed and no apply pinned the member; or
    /// the member is pinned under a table this run did not declare.
    NotKnown,
}

/// A member of a mob of this host that a row of the declaration names as
/// its acceptor, and how it stands. Shown to the host only.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeclaredMember {
    /// The member's mob, by id.
    pub mob: String,
    /// The member, by name.
    pub member: String,
    /// The pair ids of the rows IN FORCE that name it, as an acceptor or as
    /// a member that may offer. A withdrawn row is no row of this list.
    pub pairs: Vec<String>,
    /// How it stands in this load.
    pub standing: MemberStanding,
}

/// What an apply answers: what it did, what is applied now, and for each
/// member a row names as its acceptor what the apply saw of its seat.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApplyAnswer {
    /// What the apply did.
    pub outcome: ExchangeApplyOutcome,
    /// What is applied now.
    pub view: ExchangeView,
    /// Each declared member with the seat the apply found for it. A member
    /// whose mob is not loaded, or that has no one live seat, is not
    /// pinned and takes no new offer until an apply made while it is
    /// seated.
    pub members: Vec<(String, String, SeatNow)>,
    /// Each member a row names as one that may offer under it, from a mob
    /// of this host, with the seat the apply found for it; and, for a row
    /// that admits every member of its offering mob, each member that mob
    /// seats as active now, with its seat. A member that is not marked
    /// offers nothing to the other side of a row.
    pub offerers: Vec<(String, String, SeatNow)>,
}

/// What an apply read of the seats of the members its table declares, in
/// front of its mark and its record's write.
#[derive(Clone)]
struct SeatsRead {
    /// What was seen of the members a row names as its acceptor.
    members: Vec<(String, String, SeatNow)>,
    /// What was seen of the members that may offer.
    offerers: Vec<(String, String, SeatNow)>,
    /// The number of each mob's latest begin when the seats were read, by
    /// the mob's id, where that number was read.
    begins: BTreeMap<String, u64>,
}

/// The side of a row that names a declared member. The two sides are read
/// differently where the text a row holds for a member meets the members a
/// mob seats ([`declared_seat_now`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeclaredSide {
    /// The member a row names as its acceptor.
    Acceptor,
    /// A member a row lets offer under it.
    Offerer,
}

/// The seat `mob` gives a declared member now. `declared` is the text a row
/// holds for the member, as its host wrote it, and `side` is the side of
/// the row that names it.
///
/// A mob seats a member under a member id. A row's ACCEPTOR is read as an
/// offer's acceptor is
/// ([`crate::member_comms_id::work_order_acceptor_member_id`]): a name by
/// the name rule, a member id as written. A row that names its acceptor by
/// the member's name is then a row of the member seated under that name: an
/// apply reaches its seat, and the host's read shows that seat. A member a
/// row lets OFFER is read as written: its offers are admitted by the text
/// the row holds for it, so its seat is read by that text and no other.
///
/// An apply and the host's read both read a declared member's seat here,
/// so the two say one thing of a member.
pub(crate) async fn declared_seat_now(
    seats: &dyn SeatLookup,
    side: DeclaredSide,
    mob: &str,
    declared: &str,
) -> SeatNow {
    match side {
        DeclaredSide::Acceptor => {
            let seated_as = crate::member_comms_id::work_order_acceptor_member_id(declared);
            seats.seat_now(mob, &seated_as).await
        }
        DeclaredSide::Offerer => seats.seat_now(mob, declared).await,
    }
}

/// The seat `mob` gives the declared member `member` now, read for an
/// apply by the side of a row that names it ([`declared_seat_now`]): a seat
/// that could not be read refuses the apply. The refusal names the member
/// by the text its row holds.
async fn seat_read_for_an_apply(
    seats: &dyn SeatLookup,
    side: DeclaredSide,
    mob: &str,
    member: &str,
) -> Result<SeatNow, ExchangeApplyError> {
    match declared_seat_now(seats, side, mob, member).await {
        SeatNow::NotKnown => Err(ExchangeApplyError::SeatsNotKnown {
            mob: mob.to_string(),
            member: member.to_string(),
        }),
        now => Ok(now),
    }
}

/// A declaration an apply hands to the exchange's lifecycle machine, from
/// before the machine is asked to judge it until it is pinned or marked.
/// Dropped before either (the apply was refused, a seat could not be read,
/// the apply's task ended), it gives the declaration up, so the machine
/// never stays with a declaration no apply holds. It is armed before the
/// machine is asked, so a task that ends between the machine's judgement and
/// the apply's read of it leaves no declaration standing. Where the machine
/// does not take the giving up (the apply's mark was made in a blocking
/// section whose answer the apply never read), the mark is noted as a write
/// of no known outcome: "being written" never stands after the apply that
/// marked, and the declaration that mark put in flight is the owed one from
/// then on. Where the machine holds neither, nothing changes and its
/// refusal of both is logged.
struct DeclarationUnderWay<'a> {
    owner: &'a WorkOrderExchange,
    /// The declaration was pinned or marked, or the machine never took it.
    ended: bool,
}

impl Drop for DeclarationUnderWay<'_> {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        let mut state = self.owner.write_side();
        let mut machine = self.owner.machine();
        let Err(not_given_up) = machine.abandon_declaration() else {
            return;
        };
        if let Err(fault) = machine.write_outcome_not_known() {
            tracing::error!(
                %not_given_up,
                %fault,
                "a work order exchange declaration could not be given up"
            );
        }
        state.the_apply_in_flight_ended_unknown();
    }
}

/// The write of an apply's record, from the apply's mark until an end of
/// the write is noted in the machine. An apply holds it inside the
/// serialization of changes, so it is dropped before the next apply can
/// begin. Dropped with no end noted (the apply's task panicked or was
/// dropped inside the write, or the step after the write could not be
/// made), it notes the write as ended with an outcome that is not known:
/// "being written" never stands after the apply that wrote, and the
/// declaration in flight is the owed one from then on, before the next
/// holder of the serialization begins.
struct WriteOfAnApply<'a> {
    owner: &'a WorkOrderExchange,
    /// An end of the write was noted in the machine.
    noted: bool,
}

impl WriteOfAnApply<'_> {
    /// The write ended; `noted` is whether the machine holds what it left.
    fn ended(&mut self, noted: bool) {
        self.noted = noted;
    }
}

impl Drop for WriteOfAnApply<'_> {
    fn drop(&mut self) {
        if self.noted {
            return;
        }
        let mut state = self.owner.write_side();
        if let Err(fault) = self.owner.machine().write_outcome_not_known() {
            tracing::error!(
                %fault,
                "the end of a work order exchange record's write could not be noted"
            );
        }
        state.the_apply_in_flight_ended_unknown();
    }
}

/// The write of a settle's record, from before the machine is asked for its
/// leave to settle until an end of the write is noted in it. Dropped with no
/// end noted, it notes the write as ended with an outcome that is not known:
/// the settle never answers "settled", and the next settle of the row reads
/// the record. It is armed before the machine is asked, so a task that ends
/// between the machine's leave and the owner's read of it leaves no settle
/// standing; where the machine took no settle the note changes nothing and
/// the machine's refusal of it is logged.
struct WriteOfASettle<'a> {
    owner: &'a WorkOrderExchange,
    /// An end of the write was noted in the machine, or the machine gave
    /// no leave to settle.
    noted: bool,
}

impl Drop for WriteOfASettle<'_> {
    fn drop(&mut self) {
        if self.noted {
            return;
        }
        let _state = self.owner.write_side();
        if let Err(fault) = self
            .owner
            .machine()
            .settle_not_settled(WorkExchangeWriteEnd::OutcomeNotKnown)
        {
            tracing::error!(
                %fault,
                "the end of a work order exchange settle's write could not be noted"
            );
        }
    }
}

/// How a write of the record failed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RecordWriteError {
    /// Known not to have written: the record is still the one the write
    /// was computed over. Where the contract's addendum says "known to have
    /// failed", it is this end. A document that could not be made for a
    /// write is this end too: no write was begun.
    NotWritten(String),
    /// The write began and its outcome is not known: the record may hold
    /// the new document.
    OutcomeNotKnown(String),
}

/// What the owner keeps in memory beside the exchange's lifecycle machine,
/// under the guard. The machine holds the table, the rows an apply marked,
/// the members it newly names, the seats an apply pinned, what became of
/// the launch's declaration and whether this run declared the table;
/// nothing of that is kept here. Nor is a count of a mob's loads: the
/// number of a mob's latest begin is the host's mob set's, read where it is
/// needed ([`SeatLookup::while_begins_held`]).
struct ExchangeState {
    /// What each row discloses, its label and what the stored row is bound
    /// to, by pair id and generation ([`RowBeside`]).
    beside: Beside,
    /// Why the stored declaration is not in force, where it could not be
    /// read.
    unreadable: Option<String>,
    /// The declaration an apply of this run is OWED: the one whose apply
    /// ended with no known end (its write's outcome was not known, or its
    /// task ended before the write's end was noted). It is the content a
    /// later apply sends again. A later apply takes its place only by its
    /// END: one that answers ends what is owed; one whose end is not known
    /// is the owed one from then on; one known not to have written, and
    /// one refused before its mark, leave it as it is. It is forgotten
    /// where the machine owes its apply no more
    /// ([`machine_owes_an_apply_of`]). It decides nothing: whether an
    /// apply is owed is the machine's answer. Memory only.
    lost_write: Option<ExchangeDeclaration>,
    /// The declaration of the apply that is inside its record's write,
    /// from its mark until an end of that write is noted. It is held APART
    /// from the owed one, and no owed check reads it: an ordinary apply in
    /// flight owes nothing, and an apply that is owed stays owed through
    /// another apply's write. An end that is not known moves it into the
    /// owed one's place ([`Self::the_apply_in_flight_ended_unknown`]),
    /// also where the apply's task ended inside the write: the guards of
    /// the write do it. Memory only.
    in_flight: Option<ExchangeDeclaration>,
}

impl ExchangeState {
    /// The end of the apply in flight is not known: its declaration is the
    /// owed one from now on, in the place of whatever was owed before.
    /// Nothing changes where no apply is in flight.
    fn the_apply_in_flight_ended_unknown(&mut self) {
        if let Some(declaration) = self.in_flight.take() {
            self.lost_write = Some(declaration);
        }
    }
}

/// The reason shown where this release's decoder read the stored document
/// and the exchange's lifecycle holds it as no table this release makes.
const NO_TABLE_OF_THIS_RELEASE: &str = "the stored declaration is no table this release makes";

/// Whether the machine owes an apply of the OWED declaration, which is of
/// `revision` ([`ExchangeState::lost_write`]): the machine's own facts,
/// and no flag kept beside it. It is owed while the machine stands
/// unresolved (the outcome of the write is not known), and, once the
/// record was read again, while no apply of this run has answered at a
/// table that holds the declaration: the machine answers that this run did
/// not declare the table that stands (the lost write had stored, and no
/// apply answered at its revision), or that the table this run declared
/// stands below the declaration's revision (the lost write had not stored,
/// and the declaration is still to be written). A refusal, a fault and an
/// answer this release does not know say nothing of an apply that
/// answered: the apply stays owed.
///
/// The answer is the same while another write is under way (a settle's, a
/// newer apply's, the carrier's own attempt): the declaration of an apply
/// in flight is held apart and is not asked about here, the machine
/// answers whether this run declared the table in every phase of a write,
/// and the table's revision moves only with a write's known end. So an
/// apply that is owed stays owed through that write, and an ordinary apply
/// in flight, with nothing owed before it, owes nothing.
fn machine_owes_an_apply_of(machine: &mut WorkExchangeLifecycle, revision: u64) -> bool {
    if machine.stands_unresolved() {
        return true;
    }
    match machine.table_declared() {
        Ok(Ok(WorkExchangeTableAnswer::Declared { revision: table })) => table < revision,
        _ => true,
    }
}

/// Whether the machine owes an apply of this run: of the owed declaration
/// ([`machine_owes_an_apply_of`]), and of nothing else. `false` where none
/// is owed, and where the stored declaration could not be read: that state
/// stands until an operator acts. The declaration of an apply in flight is
/// not read: a write that is under way changes nothing of what is owed
/// until its end is known or known to be unknown.
///
/// A table this run did not declare owes no apply by itself. Where no
/// declaration of this run is owed, nothing of the record is put in force
/// by the carrier: the only table a pass may put in force is a declaration
/// an operator of this run made. Such a table stands in force for nobody
/// until an operator applies ([`pinned_under_a_table_no_apply_is_owed_for`]
/// is what the pass warns of).
fn machine_owes_an_apply(state: &ExchangeState, machine: &mut WorkExchangeLifecycle) -> bool {
    state.unreadable.is_none()
        && state
            .lost_write
            .as_ref()
            .is_some_and(|kept| machine_owes_an_apply_of(machine, kept.revision()))
}

/// Whether a seat an apply of this run pinned stands under a table this
/// run did not declare, with no apply of this run owed and no write under
/// way: the record was read at another revision than the one an apply of
/// this run answered at, and it was no write of this run that is still
/// owed its apply. The machine then tells an offer to the pinned member to
/// ask again, no pair of the table is in force, and no pass of the carrier
/// ends it: an operator's apply of a declaration does. A refusal, a fault
/// and an answer this release does not know say `false`: the pass warns of
/// what was read.
fn pinned_under_a_table_no_apply_is_owed_for(
    state: &ExchangeState,
    machine: &mut WorkExchangeLifecycle,
) -> bool {
    if state.unreadable.is_some() || state.in_flight.is_some() {
        return false;
    }
    if machine.stands_unresolved() || matches!(machine.record_to_write(), Ok(Some(_))) {
        return false;
    }
    if !matches!(
        machine.table_declared(),
        Ok(Ok(WorkExchangeTableAnswer::NotDeclared))
    ) {
        return false;
    }
    let a_seat_is_pinned = machine
        .accepting_marks()
        .is_ok_and(|marks| !marks.is_empty())
        || machine
            .offering_marks()
            .is_ok_and(|marks| !marks.is_empty());
    a_seat_is_pinned
        && machine.record().is_ok_and(|record| record.revision >= 1)
        && !state
            .lost_write
            .as_ref()
            .is_some_and(|kept| machine_owes_an_apply_of(machine, kept.revision()))
}

/// A fault of the exchange's lifecycle met before anything was written, as
/// the owner's error: nothing changed.
fn fault_before_a_write(fault: &impl std::fmt::Display) -> ExchangeApplyError {
    ExchangeApplyError::NotRecorded(format!(
        "the exchange's lifecycle did not take the step, and nothing changed: {fault}"
    ))
}

/// The members of mobs of this host that the rows IN FORCE of `table` name
/// as an acceptor, with the pair ids that name each: the members the host's
/// read lists as declared. A member only a withdrawn row names is not one:
/// an offer to it is answered as not declared.
fn acceptors_in_force(
    table: Option<&AppliedExchangeDeclaration>,
) -> BTreeMap<(String, String), Vec<String>> {
    let mut named: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for row in table
        .into_iter()
        .flat_map(AppliedExchangeDeclaration::in_force)
    {
        let pair = row.pair();
        if matches!(pair.routing(), ExchangeRoute::ToGateway { .. }) {
            continue;
        }
        let key = (
            pair.acceptor_mob().to_string(),
            pair.acceptor_member().name().to_string(),
        );
        let pairs = named.entry(key).or_default();
        if !pairs.iter().any(|id| id == pair.id()) {
            pairs.push(pair.id().to_string());
        }
    }
    named
}

/// The mobs of this host whose every member a row of `table` lets offer,
/// in force or withdrawn, with the pair ids of those rows: the mobs whose
/// seats an apply reads. Only a row between two mobs of this host is one:
/// no other row is served.
fn mobs_whose_every_member_offers(
    table: Option<&AppliedExchangeDeclaration>,
) -> BTreeMap<String, Vec<String>> {
    mobs_let_offer_whole_by(
        table
            .into_iter()
            .flat_map(AppliedExchangeDeclaration::pairs),
    )
}

/// The mobs of this host whose every member a row IN FORCE of `table` lets
/// offer, with the pair ids of those rows: the mobs whose marked members the
/// host's read lists. A mob only a withdrawn row names is not one: no member
/// offers under a withdrawn row.
fn mobs_whose_every_member_offers_in_force(
    table: Option<&AppliedExchangeDeclaration>,
) -> BTreeMap<String, Vec<String>> {
    mobs_let_offer_whole_by(
        table
            .into_iter()
            .flat_map(AppliedExchangeDeclaration::in_force),
    )
}

fn mobs_let_offer_whole_by<'a>(
    rows: impl Iterator<Item = &'a AppliedExchangePair>,
) -> BTreeMap<String, Vec<String>> {
    let mut mobs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows {
        let pair = row.pair();
        if !pair.served() || !matches!(pair.offerers(), ExchangeOfferers::EveryMember) {
            continue;
        }
        let pairs = mobs.entry(pair.offerer_mob().to_string()).or_default();
        if !pairs.iter().any(|id| id == pair.id()) {
            pairs.push(pair.id().to_string());
        }
    }
    mobs
}

/// The members of mobs of this host that the rows of `table` name as ones
/// that may offer under them, in force or withdrawn, with the pair ids
/// that name each: the members whose seats an apply reads. A row whose
/// offering mob is another gateway's names no member of this host, and a
/// row that admits every member of its mob names none: its members are
/// marked from the seats the mob holds as active at an apply
/// ([`mobs_whose_every_member_offers`]).
fn declared_offerers(
    table: Option<&AppliedExchangeDeclaration>,
) -> BTreeMap<(String, String), Vec<String>> {
    offerers_named_by(
        table
            .into_iter()
            .flat_map(AppliedExchangeDeclaration::pairs),
    )
}

/// The members of mobs of this host that the rows IN FORCE of `table` name
/// as ones that may offer under them, with the pair ids that name each: the
/// members the host's read lists as ones that may offer. A member only a
/// withdrawn row names is not one: it offers nothing under that row.
fn offerers_in_force(
    table: Option<&AppliedExchangeDeclaration>,
) -> BTreeMap<(String, String), Vec<String>> {
    offerers_named_by(
        table
            .into_iter()
            .flat_map(AppliedExchangeDeclaration::in_force),
    )
}

fn offerers_named_by<'a>(
    rows: impl Iterator<Item = &'a AppliedExchangePair>,
) -> BTreeMap<(String, String), Vec<String>> {
    let mut named: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for row in rows {
        let pair = row.pair();
        if matches!(pair.routing(), ExchangeRoute::FromGateway { .. }) {
            continue;
        }
        let ExchangeOfferers::Members { members } = pair.offerers() else {
            continue;
        };
        for member in members {
            let key = (pair.offerer_mob().to_string(), member.name().to_string());
            let pairs = named.entry(key).or_default();
            if !pairs.iter().any(|id| id == pair.id()) {
                pairs.push(pair.id().to_string());
            }
        }
    }
    named
}

/// What the lookup of a row's offering mob is answered, from one reading
/// of the exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OfferingMob {
    /// The row is the pair's row in force and lets the member offer: its
    /// offering mob.
    Named(String),
    /// A reading: no such row is in force, or it lets no such member
    /// offer.
    No,
    /// Nothing was read that stands: the exchange's lifecycle did not
    /// answer, or it named no row while an apply of this run is owed.
    /// Never "no": the host has not decided.
    NotAnswered,
}

/// What a use of a row is answered, from one reading of the exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowUse {
    /// The row admits the use, at this generation.
    Admitted(u64),
    /// The row, at this generation, would admit the use, and an apply
    /// marked it and has not swapped: the host has not decided. "Not
    /// known" until the apply ends or, where its record's write has no
    /// known outcome, until a declaration is applied again. An asker that
    /// was answered at another generation reads a change here, not an
    /// undecided row: its answer does not stand again whatever the apply
    /// decides.
    Undecided(u64),
    /// The exchange's lifecycle did not answer the question, or it did not
    /// admit the use while an apply of this run is owed: nothing was read
    /// of the use that stands. Never admitted, and not "not declared"
    /// either: the host has not decided.
    NotAnswered,
    /// Every other case: the use is not declared.
    #[default]
    No,
}

/// How a mob of this host uses a row, with the asker as the host resolved
/// it from the runtime's own binding: a member is named here by the name
/// the mob holds it under, never by a name a request or a model gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangeUse<'a> {
    /// A member of the offering mob offers work to the row's acceptor, by
    /// its own act: the member, the seat it acts from, and the acceptor it
    /// names. The lifecycle machine admits it only from the seat an apply
    /// pinned for the member and only under a row that stood at that
    /// apply's pin: a row put in force after it (by the launch's
    /// declaration, or by a write that was read back) admits no member's
    /// offer until an apply pins at its revision.
    Offers {
        /// The offering member.
        member: &'a str,
        /// The seat it acts from.
        seat: MemberSeat,
        /// The acceptor the offer names.
        acceptor: &'a str,
    },
    /// The other side's act on a half a member sent (its accept, its
    /// decline, its closure), brought back by this host.
    CarriedBack {
        /// The member that sent the half.
        member: &'a str,
        /// The acceptor that half names.
        acceptor: &'a str,
    },
    /// The receiving half, offered in the accepting mob by this host for
    /// the member `offerer` of the offering mob. The acceptor is asked
    /// about next, by its seat and its apply.
    CarriedIn {
        /// The offering member.
        offerer: &'a str,
    },
    /// The accepting member acts on the half it received, by its own act.
    /// The row says who may hold work from whom; that the seat the half
    /// was written for still stands is the host's own check, made on the
    /// order the question names.
    Holds {
        /// The accepting member.
        member: &'a str,
        /// The offering member the half names.
        offerer: &'a str,
    },
}

/// The members of mobs of this host that the rows of `table` name as an
/// acceptor, in force or withdrawn, with the pair ids that name each. A row
/// whose accepting mob is another gateway's names no member of this host.
fn declared_acceptors(
    table: Option<&AppliedExchangeDeclaration>,
) -> BTreeMap<(String, String), Vec<String>> {
    let mut named: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for row in table
        .into_iter()
        .flat_map(AppliedExchangeDeclaration::pairs)
    {
        let pair = row.pair();
        if matches!(pair.routing(), ExchangeRoute::ToGateway { .. }) {
            continue;
        }
        let key = (
            pair.acceptor_mob().to_string(),
            pair.acceptor_member().name().to_string(),
        );
        let pairs = named.entry(key).or_default();
        if !pairs.iter().any(|id| id == pair.id()) {
            pairs.push(pair.id().to_string());
        }
    }
    named
}

/// Where the applied declaration is kept.
#[async_trait::async_trait]
trait AppliedRecord: Send + Sync {
    /// How long it is kept. `None`: it is not kept.
    fn retention(&self) -> Option<RecordRetention>;
    /// The stored document, `None` when none was written.
    async fn read(&self) -> Result<Option<String>, String>;
    /// Replace the stored document, before this answers.
    async fn write(&self, document: &str) -> Result<(), RecordWriteError>;
}

/// The applied declaration as one realm document of the host's records: the
/// host's own, under no mob's id, so the release of a mob's records leaves
/// it. A store that keeps no realm documents keeps none of this one.
struct RealmRecord(Arc<dyn PersistentMetadataStore>);

#[async_trait::async_trait]
impl AppliedRecord for RealmRecord {
    fn retention(&self) -> Option<RecordRetention> {
        self.0.realm_document_retention()
    }

    async fn read(&self) -> Result<Option<String>, String> {
        if self.0.realm_document_retention().is_none() {
            return Ok(None);
        }
        self.0
            .realm_document(APPLIED_DECLARATION_DOCUMENT)
            .await
            .map_err(|error| error.to_string())
    }

    async fn write(&self, document: &str) -> Result<(), RecordWriteError> {
        if self.0.realm_document_retention().is_none() {
            return Ok(());
        }
        self.0
            .set_realm_document(APPLIED_DECLARATION_DOCUMENT, Some(document))
            .await
            .map_err(|error| RecordWriteError::OutcomeNotKnown(error.to_string()))
    }
}

/// The host's work order exchange: the applied declaration and its record.
///
/// One per host. With no declaration applied it holds no row, and no mob
/// exchanges an order with another.
///
/// WHAT DECIDES. Which rows are in force and at which generation, what a
/// declaration is against the table, the steps of an apply and of a settle,
/// what became of the launch's declaration, which seats an apply marked,
/// whether this run declared the table and which use a row admits are
/// decided by the exchange's lifecycle machine
/// ([`meerkat::WorkExchangeLifecycle`]) and nowhere here. This owner reads
/// and writes the record, reads the seats and the numbers of the mobs'
/// latest begins, hands the
/// machine what it read and answers what the machine answered. Beside the
/// machine's rows it keeps only what is no part of a row's authority: what
/// the row discloses, its label and what the stored row is bound to.
///
/// Three locks. THE SERIALIZATION OF CHANGES, an asynchronous lock of the
/// owner's own: an apply and a settle are one at a time from their question
/// to the machine and their read of the record to after their swap, so no
/// two are computed over the same record and the swaps are made in the
/// order of the records; it may wait on the store, and no question takes
/// it. THE GUARD, a synchronous read-write lock: its read side is a hold,
/// under which no read is handed in, no declaration, mark, swap or pin is
/// made and no load's forgetting is made; its write side is taken for each
/// of those, and no store is called and nothing is awaited under it. The
/// number of a mob's latest begin is held still, by the host's mob set,
/// only inside the write side's pin of an apply and never across a wait
/// ([`pinned_while_begins_held`]). THE MACHINE'S
/// MUTEX, taken only inside the guard and for the length of one input or
/// one question: the guard is always the outer lock and the mutex the
/// inner one, so a hold takes the guard's read side and then the mutex for
/// each question, and a step takes the guard's write side and then the
/// mutex.
///
/// What is NOT kept: a write of the record is not conditional on the record
/// it was computed over, so with records whose write can land after it has
/// answered an error, an older write can land over a newer one. The record
/// kept in SQLite and the one kept for the process do not wait after
/// writing; nothing here speaks for any other.
pub struct WorkOrderExchange {
    record: Box<dyn AppliedRecord>,
    /// The serialization of changes.
    changes: tokio::sync::Mutex<()>,
    /// The guard.
    guard: std::sync::RwLock<ExchangeState>,
    /// The exchange's lifecycle machine, inside the guard.
    machine: std::sync::Mutex<WorkExchangeLifecycle>,
    /// Where a row has the next write of an apply's record stand still and
    /// end ([`Self::end_the_next_write_with_no_known_outcome_in_tests`]).
    #[cfg(test)]
    write_ended_in_tests: std::sync::Mutex<Option<WriteEndedInTests>>,
    /// Whether the write of the second attempt of the call a row held ends
    /// as its first did.
    #[cfg(test)]
    second_write_ends_in_tests: std::sync::atomic::AtomicBool,
}

/// What a row gives to have a write of an apply's record stand still: the
/// write says that it was reached (the first), and ends when the row says
/// so (the second).
#[cfg(test)]
type WriteEndedInTests = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

/// A real apply that stands still inside its record's write, for rows of
/// what the host answers meanwhile: it marked the rows it changes and the
/// members it newly names, and it holds the serialization of changes. It
/// stands until the row lets it end ([`Self::ended`]); its record is not
/// written.
#[cfg(test)]
pub(crate) struct ApplyHeldInItsWrite {
    go_on: Arc<tokio::sync::Notify>,
    apply:
        tokio::task::JoinHandle<Result<(ExchangeApplyOutcome, ExchangeView), ExchangeApplyError>>,
}

#[cfg(test)]
impl ApplyHeldInItsWrite {
    /// Begin an apply of `declaration` on `exchange` and answer once it is
    /// inside its record's write. `None` where it did not come there
    /// within half a minute: it wrote nothing (it was refused, or the
    /// declaration is the applied one).
    pub(crate) async fn begun(
        exchange: &Arc<WorkOrderExchange>,
        declaration: ExchangeDeclaration,
    ) -> Option<Self> {
        let reached = Arc::new(tokio::sync::Notify::new());
        let go_on = Arc::new(tokio::sync::Notify::new());
        exchange.end_the_next_write_with_no_known_outcome_in_tests(
            Arc::clone(&reached),
            Arc::clone(&go_on),
        );
        let apply = tokio::spawn({
            let exchange = Arc::clone(exchange);
            async move { exchange.apply(&declaration).await }
        });
        tokio::time::timeout(std::time::Duration::from_secs(30), reached.notified())
            .await
            .ok()?;
        Some(Self { go_on, apply })
    }

    /// Let the write end, which it does with an outcome that is not known:
    /// the apply's own answer, or `None` where its task did not end.
    pub(crate) async fn ended(
        self,
    ) -> Option<Result<(ExchangeApplyOutcome, ExchangeView), ExchangeApplyError>> {
        self.go_on.notify_one();
        self.apply.await.ok()
    }
}

impl std::fmt::Debug for WorkOrderExchange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkOrderExchange").finish_non_exhaustive()
    }
}

/// What a judged declaration leaves an apply with: the machine's verdict,
/// the table that stands once the apply answers with the content beside
/// its rows, and the applied revision the declaration was judged over.
struct Judged {
    verdict: WorkExchangeOutcome<WorkExchangeDeclarationVerdict>,
    next: Option<(WorkExchangeRecord, Beside)>,
    applied: u64,
}

impl WorkOrderExchange {
    /// The exchange of a host whose records are `store`: what was applied
    /// before, and over it the declaration of this launch's options when it
    /// is newer. A launch whose options carry none keeps what was applied
    /// in the record, and nothing of it is in force in this run until an
    /// operator's apply in the run. `records` is whether the launch speaks
    /// for its composition: a candidate launch reads the record once, at
    /// this open, and applies nothing; no apply or settle is admitted in
    /// its run. It is handed to the machine at its opening and kept nowhere
    /// else.
    ///
    /// # Errors
    /// The launch's declaration holds a row of another gateway
    /// ([`ExchangeApplyRefusal::RouteNotServed`]): the launch is refused
    /// whole, and nothing was written. Or it is newer than the applied one
    /// and could not be recorded, or its record's outcome is not known:
    /// the launch must not go on as if it were in force.
    pub async fn open(
        store: Arc<dyn PersistentMetadataStore>,
        launch: Option<&ExchangeDeclaration>,
        records: bool,
    ) -> Result<Arc<Self>, ExchangeApplyError> {
        Self::open_over(Box::new(RealmRecord(store)), launch, records).await
    }

    /// A machine opened for a launch that speaks or not, over `record`'s
    /// document as read now, with the content beside the rows it holds and
    /// the reason where the document does not read. A store that did not
    /// answer is handed in as a record that does not read, as a document
    /// this release cannot decode is.
    async fn opened_over(
        record: &dyn AppliedRecord,
        speaks: bool,
    ) -> Result<(WorkExchangeLifecycle, ExchangeState), ExchangeApplyError> {
        let mut machine = WorkExchangeLifecycle::new();
        machine
            .open(
                speaks,
                record.retention().is_some(),
                u64::try_from(MAX_WITHDRAWN_UNDER_A_NEW_PAIR).unwrap_or(u64::MAX),
            )
            .map_err(|fault| fault_before_a_write(&fault))?;
        let stored = record
            .read()
            .await
            .and_then(|document| document.as_deref().map(decode_record).transpose());
        let (read, beside) = record_read_of(&stored).map_err(ExchangeApplyError::NotRecorded)?;
        let adopted = machine
            .adopt_record(&read)
            .map_err(|fault| fault_before_a_write(&fault))?;
        let unreadable = match (&stored, adopted) {
            (Err(detail), _) => Some(detail.clone()),
            (Ok(_), Ok(WorkExchangeRecordAnswer::Adopted { .. })) => None,
            // Held as no table, or an answer this release does not know:
            // no pair is in force.
            (Ok(_), Ok(_)) => Some(NO_TABLE_OF_THIS_RELEASE.to_string()),
            (Ok(_), Err(refusal)) => {
                return Err(ExchangeApplyError::NotRecorded(format!(
                    "the exchange's lifecycle refused the record's read at the open: {refusal:?}"
                )));
            }
        };
        let state = ExchangeState {
            beside: if unreadable.is_some() {
                Beside::new()
            } else {
                beside
            },
            unreadable,
            lost_write: None,
            in_flight: None,
        };
        Ok((machine, state))
    }

    /// [`Self::open`] over the record `record`.
    async fn open_over(
        record: Box<dyn AppliedRecord>,
        launch: Option<&ExchangeDeclaration>,
        records: bool,
    ) -> Result<Arc<Self>, ExchangeApplyError> {
        let (machine, state) = Self::opened_over(record.as_ref(), records).await?;
        if let Some(detail) = &state.unreadable {
            tracing::error!(
                detail,
                "the stored work order exchange declaration could not be read; no pair is in \
                 force, and the stored declaration is left as it is"
            );
        }
        let exchange = Self {
            record,
            changes: tokio::sync::Mutex::new(()),
            #[cfg(test)]
            write_ended_in_tests: std::sync::Mutex::new(None),
            #[cfg(test)]
            second_write_ends_in_tests: std::sync::atomic::AtomicBool::new(false),
            guard: std::sync::RwLock::new(state),
            machine: std::sync::Mutex::new(machine),
        };
        if let Some(launch) = launch {
            exchange.take_the_launch_declaration(launch).await?;
        }
        Ok(Arc::new(exchange))
    }

    /// Begin again over the same record as a launch that speaks and whose
    /// options carried no declaration would open over it: the record is
    /// read anew by a machine opened anew, and every mark and what this run
    /// declared are gone with the machine that held
    /// them. For rows of what a record an earlier run wrote answers to a
    /// run that declared nothing.
    #[cfg(test)]
    pub(crate) async fn reopen_as_a_launch_without_a_declaration(&self) {
        let Ok((machine, state)) = Self::opened_over(self.record.as_ref(), true).await else {
            return;
        };
        let mut held = self.write_side();
        *self.machine() = machine;
        *held = state;
    }

    /// Have the writes of the next apply that writes end with an outcome
    /// that is not known. Its first write stands still once it is reached
    /// (`reached` is told) and ends when the row says so (`go_on`); the
    /// write of the same call's second attempt ends the same way, at once.
    /// The record is not written by either. For rows of what is answered
    /// while a real apply is inside its write, and of what follows a call
    /// whose writes both ended so.
    #[cfg(test)]
    pub(crate) fn end_the_next_write_with_no_known_outcome_in_tests(
        &self,
        reached: Arc<tokio::sync::Notify>,
        go_on: Arc<tokio::sync::Notify>,
    ) {
        *self
            .write_ended_in_tests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((reached, go_on));
    }

    /// The end a row gave the write that is about to be made, once the row
    /// says to go on; `None` where no row gave one.
    #[cfg(test)]
    async fn write_ended_by_a_row_in_tests(&self) -> Option<RecordWriteError> {
        // The write of the second attempt of the call a row held.
        if self
            .second_write_ends_in_tests
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Some(RecordWriteError::OutcomeNotKnown(
                "a row ended the call's second write".to_string(),
            ));
        }
        let (reached, go_on) = self
            .write_ended_in_tests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()?;
        reached.notify_one();
        go_on.notified().await;
        self.second_write_ends_in_tests
            .store(true, std::sync::atomic::Ordering::SeqCst);
        Some(RecordWriteError::OutcomeNotKnown(
            "a row ended the write".to_string(),
        ))
    }

    fn read_side(&self) -> std::sync::RwLockReadGuard<'_, ExchangeState> {
        self.guard
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write_side(&self) -> std::sync::RwLockWriteGuard<'_, ExchangeState> {
        self.guard
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The machine, for one input or one question. The caller holds a side
    /// of the guard: the guard is the outer lock.
    fn machine(&self) -> std::sync::MutexGuard<'_, WorkExchangeLifecycle> {
        self.machine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Make a step under the guard's write side and the machine's mutex.
    /// The steps are made in a blocking section of the owner's task, so
    /// that no worker of the runtime is parked with other work queued
    /// behind it: taking the write side waits for every operation then
    /// inside the read side.
    async fn exchange<R: Send + 'static>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut ExchangeState, &mut WorkExchangeLifecycle) -> R + Send + 'static,
    ) -> Result<R, String> {
        let owner = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let mut state = owner.write_side();
            let mut machine = owner.machine();
            change(&mut state, &mut machine)
        })
        .await
        .map_err(|error| format!("the owner's blocking section did not end: {error}"))
    }

    /// The reason shown for a stored declaration that does not read.
    fn unreadable_reason(&self) -> String {
        self.read_side()
            .unreadable
            .clone()
            .unwrap_or_else(|| NO_TABLE_OF_THIS_RELEASE.to_string())
    }

    /// Hand the launch's declaration to the machine over the record as read
    /// at the open, and write the record where the machine asks for it. It
    /// runs in place: no owner is handed out before it ends, so nothing
    /// else holds the guard, no question is asked during the launch's
    /// write, and the table the machine holds is the record.
    async fn take_the_launch_declaration(
        &self,
        launch: &ExchangeDeclaration,
    ) -> Result<(), ExchangeApplyError> {
        let (answer, to_write) = {
            let state = self.read_side();
            let mut machine = self.machine();
            let record = machine
                .record()
                .map_err(|fault| fault_before_a_write(&fault))?;
            let declared = declaration_of(launch, &record, &state.beside)
                .map_err(ExchangeApplyError::NotRecorded)?;
            let answer = machine
                .declare_launch(&declared)
                .map_err(|fault| fault_before_a_write(&fault))?;
            let to_write = machine
                .record_to_write()
                .map_err(|fault| fault_before_a_write(&fault))?
                .map(|to_write| {
                    let beside = beside_after(launch, &to_write, &state.beside);
                    (to_write, beside)
                });
            (answer, to_write)
        };
        match answer {
            WorkExchangeLaunchAnswer::Standing(standing) => {
                self.note_the_launchs_standing(launch.revision(), standing);
                Ok(())
            }
            // A row whose other mob is another gateway's is not served by
            // this release: the launch is refused whole, and going on with
            // what was applied before would be a fallback nobody asked for.
            // The words name the first such row, as the parser reads it.
            WorkExchangeLaunchAnswer::Refused(WorkExchangeLaunchRefusal::RouteNotServed) => Err(
                ExchangeApplyError::Refused(launch.route_not_served().unwrap_or(
                    ExchangeApplyRefusal::RouteNotServed {
                        pair: String::new(),
                    },
                )),
            ),
            WorkExchangeLaunchAnswer::WriteRequested { .. } => {
                let Some((to_write, beside)) = to_write else {
                    return Err(ExchangeApplyError::NotRecorded(
                        "the exchange's lifecycle asked for a write and holds no record to write"
                            .to_string(),
                    ));
                };
                let written = match document_of(&to_write, &beside) {
                    Ok(document) => self.record.write(&document).await,
                    Err(detail) => Err(RecordWriteError::NotWritten(detail)),
                };
                match written {
                    Ok(()) => {
                        let mut state = self.write_side();
                        self.machine().launch_written().map_err(|fault| {
                            ExchangeApplyError::OutcomeNotKnown {
                                pending: Vec::new(),
                                detail: format!(
                                    "the launch's declaration is recorded and the exchange's \
                                     lifecycle did not take the swap: {fault}"
                                ),
                            }
                        })?;
                        state.beside = beside;
                        Ok(())
                    }
                    Err(RecordWriteError::NotWritten(detail)) => {
                        let _state = self.write_side();
                        let _refused = self.machine().write_not_written();
                        Err(ExchangeApplyError::NotRecorded(detail))
                    }
                    Err(RecordWriteError::OutcomeNotKnown(detail)) => {
                        let _state = self.write_side();
                        let _refused = self.machine().write_outcome_not_known();
                        Err(ExchangeApplyError::OutcomeNotKnown {
                            pending: Vec::new(),
                            detail,
                        })
                    }
                }
            }
            // Another refusal, or an answer this release does not know: the
            // launch does not go on as if its declaration were in force.
            other => Err(ExchangeApplyError::NotRecorded(format!(
                "the launch's work order exchange declaration was not taken: {other:?}"
            ))),
        }
    }

    /// The log line of a launch's declaration that the applied one stands
    /// over.
    fn note_the_launchs_standing(&self, launch: u64, standing: WorkExchangeLaunchStanding) {
        let applied = {
            let _state = self.read_side();
            self.machine().revision()
        };
        match standing {
            WorkExchangeLaunchStanding::OlderThanApplied => tracing::warn!(
                applied,
                launch,
                "the launch's work order exchange declaration is older than the applied one; \
                 the applied declaration stands"
            ),
            WorkExchangeLaunchStanding::ConflictsWithApplied => tracing::warn!(
                revision = applied,
                "the launch's work order exchange declaration has the applied revision with \
                 other content; the applied declaration stands"
            ),
            WorkExchangeLaunchStanding::TooManyWithdrawn => tracing::warn!(
                launch,
                "the launch's work order exchange declaration puts a pair in force over too \
                 many withdrawn pairs; the applied declaration stands"
            ),
            _ => {}
        }
    }

    /// The machine's refusal of a change, as the owner's error. Nothing
    /// changed. `declaration` is the apply's, for the words of a refused
    /// route: they name the first such row, as the parser reads it.
    fn refused(
        refusal: WorkExchangeLifecycleRefusal,
        declaration: Option<&ExchangeDeclaration>,
    ) -> ExchangeApplyError {
        match refusal {
            WorkExchangeLifecycleRefusal::CandidateLaunch => ExchangeApplyError::CandidateLaunch,
            WorkExchangeLifecycleRefusal::RecordsKeepNothing => {
                ExchangeApplyError::RecordsKeepNothing
            }
            WorkExchangeLifecycleRefusal::RouteNotServed => ExchangeApplyError::Refused(
                declaration
                    .and_then(ExchangeDeclaration::route_not_served)
                    .unwrap_or(ExchangeApplyRefusal::RouteNotServed {
                        pair: String::new(),
                    }),
            ),
            // Every other refusal, and one this release does not know:
            // nothing ran and nothing changed.
            other => ExchangeApplyError::NotRecorded(format!(
                "the exchange's lifecycle refused the change, and nothing changed: {other:?}"
            )),
        }
    }

    /// Read the stored declaration, which every change is computed over,
    /// and hand it to the machine whole, under one exclusive hold: the
    /// machine's table is exchanged for it and what an apply marked is
    /// cleared, whatever the change then answers. A stored declaration this
    /// release cannot read is handed in as one (no pair in force, the
    /// reason shown) and refuses the change; a read that fails as a store
    /// error hands nothing in and clears no mark.
    async fn read_the_record(self: &Arc<Self>) -> Result<(), ExchangeApplyError> {
        let document = self.record.read().await.map_err(|error| {
            ExchangeApplyError::NotRecorded(format!(
                "the stored declaration could not be read from the records: {error}"
            ))
        })?;
        let decoded = document.as_deref().map(decode_record).transpose();
        let (read, beside) = record_read_of(&decoded).map_err(ExchangeApplyError::NotRecorded)?;
        let undecoded = decoded.err();
        let adopted = self
            .exchange(move |state, machine| {
                let adopted = machine.adopt_record(&read);
                match &adopted {
                    Ok(Ok(WorkExchangeRecordAnswer::Adopted { .. })) => {
                        state.beside = beside;
                        state.unreadable = None;
                    }
                    // Held as no table, or an answer this release does not
                    // know: no pair is in force.
                    Ok(Ok(_)) => {
                        state.beside = Beside::new();
                        state.unreadable =
                            Some(undecoded.unwrap_or_else(|| NO_TABLE_OF_THIS_RELEASE.to_string()));
                    }
                    // Refused, or a fault: nothing was handed in.
                    Ok(Err(_)) | Err(_) => {}
                }
                adopted
            })
            .await
            .map_err(ExchangeApplyError::NotRecorded)?;
        match adopted {
            Ok(Ok(WorkExchangeRecordAnswer::Adopted { .. })) => Ok(()),
            Ok(Ok(_)) => Err(ExchangeApplyError::Unreadable(self.unreadable_reason())),
            Ok(Err(refusal)) => Err(Self::refused(refusal, None)),
            Err(fault) => Err(fault_before_a_write(&fault)),
        }
    }

    /// The marks standing now, by pair id and generation.
    fn pending(&self) -> Vec<(String, u64)> {
        let _state = self.read_side();
        self.machine()
            .marked_rows()
            .unwrap_or_default()
            .iter()
            .map(shown_key)
            .collect()
    }

    /// Apply with no live seats for tests of the declaration and record.
    #[cfg(test)]
    pub async fn apply(
        self: &Arc<Self>,
        declaration: &ExchangeDeclaration,
    ) -> Result<(ExchangeApplyOutcome, ExchangeView), ExchangeApplyError> {
        let answer = self
            .apply_to_current_seats(declaration, Arc::new(NoSeats))
            .await?;
        Ok((answer.outcome, answer.view))
    }

    /// Apply `declaration` at run time. It is computed over the record,
    /// never over the table; the rows it changes or removes are marked
    /// pending before its record is written; then it is recorded, then in
    /// force, and only then does this answer "applied". A row it does not
    /// hold admits nothing from the mark on, and stays as a withdrawn row
    /// until its orders are ended. A declaration the record already holds
    /// still completes: the table is exchanged for the record and the marks
    /// are cleared. Its question to the machine, its read of the record,
    /// its write and its swap run as a task of the owner's own, so a caller
    /// that goes away does not leave an apply half made.
    ///
    /// For each member a row names as its acceptor, `seats` reads its
    /// current seat. An apply that succeeds, including an unchanged
    /// declaration, pins those seats for this load of their mobs. Applying
    /// the same declaration again writes nothing and pins the seats the
    /// members have now. An apply loads no mob, and a member whose mob is
    /// not loaded, or that has no one live seat, is not pinned. An apply
    /// that answers an error pins nothing and leaves the earlier pins.
    ///
    /// # Errors
    /// [`ExchangeApplyError`]: nothing changed, except
    /// [`ExchangeApplyError::OutcomeNotKnown`], where the record may hold
    /// what was written and the marked rows answer unknown until a
    /// declaration is applied again.
    /// [`ExchangeApplyError::SeatsNotKnown`] is returned when
    /// `seats` could not read the seat of a member the declaration names,
    /// or of a member of a mob whose every member a row lets offer:
    /// nothing is marked, written or pinned.
    pub async fn apply_to_current_seats(
        self: &Arc<Self>,
        declaration: &ExchangeDeclaration,
        seats: Arc<dyn SeatLookup>,
    ) -> Result<ApplyAnswer, ExchangeApplyError> {
        let section = tokio::spawn(Arc::clone(self).apply_section(declaration.clone(), seats));
        section.await.unwrap_or_else(|error| {
            Err(ExchangeApplyError::OutcomeNotKnown {
                pending: self.pending(),
                detail: format!("the owner's task ended without an answer: {error}"),
            })
        })
    }

    /// One apply, inside its section. The machine is asked whether the
    /// apply may begin before the record is read; then the apply is made
    /// ([`Self::apply_once`]).
    ///
    /// AFTER A WRITE OF NO KNOWN OUTCOME the machine stands unresolved,
    /// and the same call, under the same serialization of changes, reads
    /// the record back and declares the same declaration again, ONCE. The
    /// write had committed: nothing is written, the seats are pinned, and
    /// the apply answers applied. It had not: the declaration is written
    /// again. That write's outcome is not known either: the apply answers
    /// that error, and no third write is made in the call; the owner keeps
    /// the declaration as the owed one for one more apply at the carrier's
    /// next pass ([`Self::apply_again_what_a_lost_write_owes`]). Whether an
    /// apply is owed is the machine's answer
    /// ([`machine_owes_an_apply_of`]), never a flag kept here.
    ///
    /// WHAT THE CALL'S END LEAVES OWED. A call that answers ends whatever
    /// was owed before it. A call whose end is not known (a write's
    /// outcome, or its task ending inside a write) leaves its own
    /// declaration as the owed one, in the place of an earlier one. A call
    /// that as a whole wrote nothing (its one write is known not to have
    /// written; or, after a first write of no known outcome, its second
    /// attempt over the record read back was refused before its mark, was
    /// refused for what the declaration is, or made a write known not to
    /// have written) leaves what was owed before it as the machine owes
    /// it: a known answer that is no apply says nothing of an earlier
    /// apply whose end is not known, and the carrier's next pass judges
    /// that earlier declaration on its own merits. A call refused before
    /// its mark changes nothing of it.
    async fn apply_section(
        self: Arc<Self>,
        declaration: ExchangeDeclaration,
        seats: Arc<dyn SeatLookup>,
    ) -> Result<ApplyAnswer, ExchangeApplyError> {
        let authorities = declaration
            .pairs
            .iter()
            .map(authority_of)
            .collect::<Result<Vec<_>, _>>()
            .map_err(ExchangeApplyError::NotRecorded)?;
        let _one_at_a_time = self.changes.lock().await;
        // May the apply begin? An apply refused here (a row of another
        // gateway, a candidate launch, records that keep nothing) read
        // nothing: nothing is marked, written or pinned.
        let begun = {
            let _state = self.read_side();
            self.machine().apply_may_begin(authorities.iter())
        };
        match begun {
            Ok(Ok(())) => {}
            Ok(Err(refusal)) => return Err(Self::refused(refusal, Some(&declaration))),
            Err(fault) => return Err(fault_before_a_write(&fault)),
        }
        // What was owed before this call: it stands again where the call
        // as a whole turns out to have written nothing.
        let owed_before = self.read_side().lost_write.clone();
        // The seats this call read, kept for its second attempt: they are
        // read once, in front of the first mark.
        let mut read = None;
        // Whether this call's second attempt ended with a known answer
        // that is no apply: the call as a whole wrote nothing that stands
        // for its declaration. Its declaration was refused for what it is
        // over the record read back; or the record read back does not hold
        // it and the attempt ended with a known error (its write is known
        // not to have written, or it was refused before its mark).
        let mut wrote_nothing = false;
        let first = self.apply_once(&declaration, &seats, &mut read).await;
        let ended = match first {
            Err(ExchangeApplyError::OutcomeNotKnown { pending, detail })
                if self.stands_unresolved() =>
            {
                match self.apply_once(&declaration, &seats, &mut read).await {
                    // Whether the first write had committed (nothing was
                    // written now) or not (it was written now), the
                    // declaration is the applied one by this call.
                    Ok(answer) => Ok(ApplyAnswer {
                        outcome: ExchangeApplyOutcome::Applied,
                        ..answer
                    }),
                    Err(again @ ExchangeApplyError::OutcomeNotKnown { .. }) => Err(again),
                    // The record was read back and the declaration was
                    // refused for what it is: a known answer, and no apply.
                    Err(again @ ExchangeApplyError::Refused(_)) => {
                        wrote_nothing = true;
                        Err(again)
                    }
                    // The apply made again did not answer. Where the
                    // record may hold the declaration (it was not read
                    // back; or it was, stands at the declaration's
                    // revision, and a seat or the mob set could not be
                    // read, or the pin was not made), no apply has
                    // answered for what this call's write left: the
                    // outcome is still not known to the caller, and a
                    // later pass of the carrier applies again.
                    Err(again) if self.the_record_may_hold(&declaration) => {
                        Err(ExchangeApplyError::OutcomeNotKnown {
                            pending,
                            detail: format!(
                                "{detail}; the apply made again did not answer: {again}"
                            ),
                        })
                    }
                    // The record was read back and does not hold the
                    // declaration, and the second attempt ended with a
                    // known error (its write is known not to have
                    // written, or it was refused before its mark): neither
                    // write stored, and that error is the known answer.
                    Err(again) => {
                        wrote_nothing = true;
                        Err(again)
                    }
                }
            }
            first => first,
        };
        // A row's hold of this call's writes ends with the call.
        #[cfg(test)]
        self.second_write_ends_in_tests
            .store(false, std::sync::atomic::Ordering::SeqCst);
        // The call's first write ended with no known outcome and its
        // declaration took the owed one's place; the call then got a known
        // answer that is no apply. What was owed before the call stands
        // again, whatever ended the second attempt, and the carrier's next
        // pass judges that earlier declaration on its own merits.
        if wrote_nothing {
            let restored = self
                .exchange(move |state, _| state.lost_write = owed_before)
                .await;
            if let Err(detail) = restored {
                tracing::error!(
                    detail,
                    "the declaration owed before an apply that wrote nothing was not put back"
                );
            }
        }
        // An apply that answered is the newest apply: it ends whatever was
        // owed, this call's own declaration or an older one.
        self.keep_only_what_the_machine_owes(ended.is_ok()).await;
        ended
    }

    /// Whether the record may hold `declaration` once a call's second
    /// attempt has ended: the record was not read back since a write of no
    /// known outcome, it could not be read, or it was read and stands at
    /// the declaration's revision.
    fn the_record_may_hold(&self, declaration: &ExchangeDeclaration) -> bool {
        let state = self.read_side();
        let machine = self.machine();
        state.unreadable.is_some()
            || machine.stands_unresolved()
            || machine.revision() == declaration.revision()
    }

    /// Whether the machine stands unresolved: a write of this run ended
    /// with no known outcome, and the record was not read again since.
    fn stands_unresolved(&self) -> bool {
        let _state = self.read_side();
        self.machine().stands_unresolved()
    }

    /// What stays of the owed declaration once an attempt of an apply has
    /// ended. `answered`: the attempt gave a known answer that ends what is
    /// owed (an apply answered, or the owed declaration itself was refused
    /// for what it is); then it is forgotten. Otherwise it is kept exactly
    /// while the machine owes its apply ([`machine_owes_an_apply_of`]): an
    /// attempt that was refused before it answered (a seat that could not
    /// be read, a mob set that was busy, a record that did not answer), or
    /// whose write is known not to have written, leaves it owed, though
    /// that attempt read the record and the machine stands unresolved no
    /// more.
    async fn keep_only_what_the_machine_owes(self: &Arc<Self>, answered: bool) {
        let kept = self
            .exchange(move |state, machine| {
                if answered {
                    state.lost_write = None;
                    return;
                }
                let owed = state
                    .lost_write
                    .as_ref()
                    .is_some_and(|kept| machine_owes_an_apply_of(machine, kept.revision()));
                if !owed {
                    state.lost_write = None;
                }
            })
            .await;
        if let Err(detail) = kept {
            tracing::error!(
                detail,
                "the declaration owed an apply was not looked at again"
            );
        }
    }

    /// Make the apply the machine owes, where it owes one: ONE attempt, with
    /// one write at most. `None` where nothing is owed. The host's carrier
    /// asks this at the start of each pass.
    ///
    /// The apply that can be owed is of the OWED DECLARATION: one an
    /// operator of this run gave, whose apply ended with no known end. It
    /// is applied again where the machine owes its apply
    /// ([`machine_owes_an_apply_of`]). Where the record read back holds
    /// it, nothing is written and the seats are pinned, after which this
    /// run declared the table; where the record does not hold it, it is
    /// written. So a write whose end the owner did not see (its task ended
    /// inside the write), or whose second answer was not known either, is
    /// made up for by a later pass, and by no loop in a call.
    ///
    /// NOTHING IS APPLIED FROM THE RECORD ALONE. Where no declaration of
    /// this run is owed, a table this run did not declare stays in force
    /// for nobody until an operator applies, whatever seat an earlier
    /// apply pinned: the only table a pass may put in force is a
    /// declaration an operator of this run made. The pass warns of that
    /// state ([`Self::stands_pinned_under_a_table_no_apply_is_owed_for`]).
    ///
    /// An attempt that ends with a known answer ends what is owed: it
    /// applied, or the declaration was refused for what it is (it is older
    /// than the table by now, or it conflicts with it). An attempt that is
    /// refused before it answers (a seat that cannot be read at that
    /// moment, a busy mob set, a record that does not answer), or whose
    /// own write is known not to have written, leaves the apply owed, and
    /// the next pass makes one more attempt: such an attempt may have read
    /// the record back, after which the machine stands unresolved no more,
    /// and what is owed is then read from the machine's answer that this
    /// run did not declare the table that stands, or that the table it
    /// declared stands below the declaration. Where the machine answers
    /// that the owed declaration's apply may not begin, nothing is read
    /// and the ask answers the cause, at each pass.
    ///
    /// AN OPERATOR'S APPLY ends what is owed when it answers, and takes
    /// its place when its own end is not known. One that is refused, or
    /// answers that nothing was recorded, leaves the owed apply owed.
    ///
    /// What is kept is the declaration alone, in memory: a restart keeps
    /// nothing, and the launch declares. That a declaration is kept
    /// decides nothing: whether its apply is owed is asked of the machine.
    /// It never waits for a change that is under way: an apply or a settle
    /// then holds the serialization, and the pass that asks goes on.
    pub async fn apply_again_what_a_lost_write_owes(
        self: &Arc<Self>,
        seats: Arc<dyn SeatLookup>,
    ) -> Option<Result<ApplyAnswer, ExchangeApplyError>> {
        // A pass with no declaration owed has nothing to send, and starts
        // no task.
        let kept = {
            let state = self.read_side();
            state.lost_write.is_some()
        };
        if !kept {
            return None;
        }
        let section = tokio::spawn(Arc::clone(self).apply_again_section(seats));
        section.await.unwrap_or_else(|error| {
            Some(Err(ExchangeApplyError::OutcomeNotKnown {
                pending: self.pending(),
                detail: format!("the owner's task ended without an answer: {error}"),
            }))
        })
    }

    async fn apply_again_section(
        self: Arc<Self>,
        seats: Arc<dyn SeatLookup>,
    ) -> Option<Result<ApplyAnswer, ExchangeApplyError>> {
        let _one_at_a_time = self.changes.try_lock().ok()?;
        // Owed only where the machine says so; the owed declaration is the
        // content to send and decides nothing.
        let owed = {
            let state = self.read_side();
            let mut machine = self.machine();
            state
                .lost_write
                .clone()
                .filter(|kept| machine_owes_an_apply_of(&mut machine, kept.revision()))
        };
        let Some(declaration) = owed else {
            // Nothing is owed: what is kept is forgotten.
            self.keep_only_what_the_machine_owes(true).await;
            return None;
        };
        // May the owed declaration's apply begin? Asked before the record
        // is read, as for an operator's apply. Where it may not, nothing is
        // read, marked, written or pinned, and the ask answers the cause at
        // each pass: a refusal for what the declaration is ends what is
        // owed, and any other leaves the apply owed until an operator
        // applies a declaration.
        let begun = declaration
            .pairs
            .iter()
            .map(authority_of)
            .collect::<Result<Vec<_>, _>>()
            .map(|authorities| {
                let _state = self.read_side();
                self.machine().apply_may_begin(authorities.iter())
            });
        let may_not_begin = match begun {
            Ok(Ok(Ok(()))) => None,
            Ok(Ok(Err(refusal))) => Some(Self::refused(refusal, Some(&declaration))),
            Ok(Err(fault)) => Some(fault_before_a_write(&fault)),
            Err(detail) => Some(ExchangeApplyError::NotRecorded(detail)),
        };
        if let Some(error) = may_not_begin {
            let answered = matches!(error, ExchangeApplyError::Refused(_));
            self.keep_only_what_the_machine_owes(answered).await;
            return Some(Err(error));
        }
        let mut read = None;
        let ended = self
            .apply_once(&declaration, &seats, &mut read)
            .await
            .map(|answer| ApplyAnswer {
                outcome: ExchangeApplyOutcome::Applied,
                ..answer
            });
        // Applied, or refused for what the declaration is: a known answer.
        // Any other end leaves the apply owed while the machine says so,
        // also where this attempt's own write is known not to have
        // written: no operator was answered by it, and the owed
        // declaration was never taken out of its place by this attempt's
        // mark.
        let answered = matches!(ended, Ok(_) | Err(ExchangeApplyError::Refused(_)));
        self.keep_only_what_the_machine_owes(answered).await;
        Some(ended)
    }

    /// Whether a seat an apply of this run pinned stands under a table
    /// this run did not declare while no apply of this run is owed
    /// ([`pinned_under_a_table_no_apply_is_owed_for`]). No pair of that
    /// table is in force, an offer to the pinned member is told to ask
    /// again, and no pass of the carrier ends it: an operator's apply of a
    /// declaration does. The carrier warns of it at each pass.
    pub fn stands_pinned_under_a_table_no_apply_is_owed_for(&self) -> bool {
        let state = self.read_side();
        let mut machine = self.machine();
        pinned_under_a_table_no_apply_is_owed_for(&state, &mut machine)
    }

    /// One attempt of an apply, inside the serialization of changes: the
    /// record is read and handed in; the declaration is handed in and
    /// judged in one hold; the seats of the members the table that stands
    /// once the apply answers declares are read once, in front of the mark
    /// and the record's write: a seat that could not be read refuses the
    /// apply before anything is marked, written or pinned
    /// ([`ExchangeApplyError::SeatsNotKnown`]), and the seats pinned with
    /// the swap are the seats that read gave. `read_before` is where a call
    /// keeps that read: an attempt that finds it filled reads no seat
    /// again.
    ///
    /// A member that is placed again while the record is written is pinned
    /// at the seat it held before. An offer to it is then refused as not
    /// live, and the read shows it not pinned, until the next apply.
    ///
    /// The number of each mob's latest begin is read with the seats and
    /// dropped, and read again, held still, inside the blocking section of
    /// the pin ([`pinned_while_begins_held`]): that section is the only
    /// place where the numbers are held, and it is synchronous code.
    async fn apply_once(
        self: &Arc<Self>,
        declaration: &ExchangeDeclaration,
        seats: &Arc<dyn SeatLookup>,
        read_before: &mut Option<SeatsRead>,
    ) -> Result<ApplyAnswer, ExchangeApplyError> {
        self.read_the_record().await?;

        // From before the judgement until the declaration is pinned or
        // marked, the guard gives it up whatever ends this apply. It is
        // armed before the section that hands the declaration in: a
        // section that ends with no answer after the machine took the
        // declaration does not leave the machine declaring.
        let mut under_way = DeclarationUnderWay {
            owner: self,
            ended: false,
        };
        let declared = declaration.clone();
        let judged = self
            .exchange(move |state, machine| {
                let applied = machine.revision();
                let handed = machine
                    .record()
                    .map_err(|fault| fault.to_string())
                    .and_then(|record| {
                        declaration_of(&declared, &record, &state.beside)
                            .map(|value| (record, value))
                    });
                let (record, value) = match handed {
                    Ok(handed) => handed,
                    Err(detail) => return Err(detail),
                };
                let verdict = machine.declare(&value);
                // The table that stands once this apply answers: the one a
                // step would write, or the record as it is.
                let next = match &verdict {
                    Ok(Ok(_)) => {
                        let next = machine
                            .record_after_the_declaration()
                            .ok()
                            .flatten()
                            .unwrap_or(record);
                        let beside = beside_after(&declared, &next, &state.beside);
                        Some((next, beside))
                    }
                    Ok(Err(_)) | Err(_) => None,
                };
                Ok(Judged {
                    verdict,
                    next,
                    applied,
                })
            })
            .await;
        let judged = match judged {
            Ok(Ok(judged)) => judged,
            // The declaration was not handed in: the machine holds none.
            Ok(Err(detail)) => {
                under_way.ended = true;
                return Err(ExchangeApplyError::NotRecorded(detail));
            }
            // The section did not end: the guard gives up what the machine
            // may hold.
            Err(detail) => return Err(ExchangeApplyError::NotRecorded(detail)),
        };
        // The machine holds the declaration where it judged it.
        under_way.ended = !matches!(judged.verdict, Ok(Ok(_)));
        let verdict = match judged.verdict {
            Ok(Ok(verdict)) => verdict,
            Ok(Err(WorkExchangeLifecycleRefusal::Rollback)) => {
                return Err(ExchangeApplyError::Refused(
                    ExchangeApplyRefusal::Rollback {
                        applied: judged.applied,
                    },
                ));
            }
            Ok(Err(WorkExchangeLifecycleRefusal::Conflict)) => {
                return Err(ExchangeApplyError::Refused(
                    ExchangeApplyRefusal::Conflict {
                        revision: judged.applied,
                    },
                ));
            }
            Ok(Err(WorkExchangeLifecycleRefusal::Unreadable)) => {
                return Err(ExchangeApplyError::Unreadable(self.unreadable_reason()));
            }
            Ok(Err(refusal)) => return Err(Self::refused(refusal, Some(declaration))),
            Err(fault) => return Err(fault_before_a_write(&fault)),
        };
        let Some((next, beside_next)) = judged.next else {
            return Err(ExchangeApplyError::NotRecorded(
                "the exchange's lifecycle judged the declaration and showed no table".to_string(),
            ));
        };
        let outcome = match verdict {
            WorkExchangeDeclarationVerdict::Unchanged => ExchangeApplyOutcome::Unchanged,
            WorkExchangeDeclarationVerdict::Step => ExchangeApplyOutcome::Applied,
            WorkExchangeDeclarationVerdict::Conflict => {
                return Err(ExchangeApplyError::Refused(
                    ExchangeApplyRefusal::Conflict {
                        revision: judged.applied,
                    },
                ));
            }
            WorkExchangeDeclarationVerdict::TooManyWithdrawn => {
                // The withdrawn rows that would stand, counted in the
                // record the machine shows for the step.
                let withdrawn = next
                    .rows
                    .iter()
                    .filter(|row| {
                        matches!(row.standing, WorkExchangeTableStanding::Withdrawn { .. })
                    })
                    .count();
                return Err(ExchangeApplyError::Refused(
                    ExchangeApplyRefusal::TooManyWithdrawn { withdrawn },
                ));
            }
            // A verdict this release does not know: the declaration is
            // given up and nothing changed.
            other => {
                return Err(ExchangeApplyError::NotRecorded(format!(
                    "the exchange's lifecycle judged the declaration as {other:?}, which this \
                     release does not know; nothing changed"
                )));
            }
        };

        // The seats of the members the table that stands once this apply
        // answers declares, read before anything is marked or written. A
        // call's second attempt pins the seats its first attempt read: the
        // table that stands is the same one.
        let read = match read_before.clone() {
            Some(read) => read,
            None => {
                let table =
                    applied_of(&next, &beside_next).map_err(ExchangeApplyError::NotRecorded)?;
                let read = self
                    .read_current_seats(seats.as_ref(), table.as_ref())
                    .await?;
                *read_before = Some(read.clone());
                read
            }
        };
        let members = read.members.clone();
        let offerers = read.offerers.clone();
        // An apply that writes pins with its swap, in one step: no answer
        // is read between the two. One that writes nothing has only the
        // pin to make.
        if outcome == ExchangeApplyOutcome::Applied {
            self.mark_record_and_swap(
                &mut under_way,
                declaration.clone(),
                read,
                beside_next,
                Arc::clone(seats),
            )
            .await?;
        } else {
            let lookup = Arc::clone(seats);
            let pinned = self
                .exchange(move |_, machine| {
                    let seats = seats_read_of(&read);
                    pinned_while_begins_held(lookup.as_ref(), &seats, |now| {
                        machine
                            .pin_unchanged(&seats, now)
                            .map(|_| ())
                            .map_err(|fault| fault.to_string())
                    })
                })
                .await;
            // The pin was not made, by a fault: the lifecycle did not take
            // the step, the blocking section did not end, or the lookup
            // made no reading of the mobs' begins. The record holds the
            // declaration and this apply wrote nothing, marked nothing and
            // pinned nothing; the earlier pins stand. That is a KNOWN
            // outcome, nothing changed, and it leaves nothing owed by
            // itself: where this declaration was the owed one already it
            // stays owed, by the lifecycle's own answer.
            let not_pinned = |detail: String| {
                ExchangeApplyError::NotRecorded(format!(
                    "the declaration is the applied one; its seats were not pinned, and \
                     nothing changed: {detail}"
                ))
            };
            // Any end but the pin leaves the declaration to its guard,
            // which gives it up.
            match pinned {
                Ok(Ok(Ok(()))) => under_way.ended = true,
                // The mob set was busy at the pin: this apply wrote
                // nothing, marked nothing and pinned nothing.
                Ok(Err(PinNotMade::SetBusy(mob))) => {
                    return Err(ExchangeApplyError::BeginsNotRead { mob });
                }
                Ok(Err(PinNotMade::NotAsked)) => {
                    return Err(not_pinned(
                        "the numbers of the mobs' begins were not read".to_string(),
                    ));
                }
                Ok(Ok(Err(detail))) | Err(detail) => return Err(not_pinned(detail)),
            }
        }
        Ok(ApplyAnswer {
            outcome,
            view: self.view_now(),
            members,
            offerers,
        })
    }

    /// The mark, the record's write and the swap of an apply, with the
    /// three ends of the write: known not to have written (the machine
    /// clears this apply's own mark and nothing changed), written (the
    /// swap, which clears the marks and pins the seats `read` in the same
    /// step), and an outcome that is not known (the marks stay, and the
    /// members the apply newly names are kept as named by a write of no
    /// known outcome).
    ///
    /// With the mark the owner holds `declaration` as the apply IN FLIGHT,
    /// in memory and apart from the declaration an apply is owed. The
    /// write's end decides what becomes of the two. Written and swapped:
    /// this apply answered, and nothing is in flight or owed. Known not to
    /// have written: nothing is in flight, and what was owed before stays
    /// owed. An outcome that is not known, or the apply's task ending
    /// inside the write: this declaration is the owed one from then on,
    /// and it is what a later apply sends again
    /// ([`Self::apply_again_what_a_lost_write_owes`]).
    ///
    /// From the mark until the write ends, an offer to any name of a mob
    /// in which this apply names a new acceptor is "not known"
    /// ([`OfferAnswer::NotKnown`]). For every name but the ones the apply
    /// newly names, that answer never outlasts the write:
    /// whatever ends this apply before an end of its write was noted (its
    /// task panics or is dropped inside the write, or the step after the
    /// write could not be made), its mark is noted as a write of no known
    /// outcome ([`WriteOfAnApply`]), before the next apply can begin.
    async fn mark_record_and_swap(
        self: &Arc<Self>,
        under_way: &mut DeclarationUnderWay<'_>,
        declaration: ExchangeDeclaration,
        read: SeatsRead,
        beside: Beside,
        lookup: Arc<dyn SeatLookup>,
    ) -> Result<(), ExchangeApplyError> {
        // The mark, and what the machine asks to be written: the record
        // the step leaves. `beside` is the content that stands beside its
        // rows once it is written.
        let marked = self
            .exchange(move |state, machine| {
                if let Err(fault) = machine.mark_apply() {
                    return (false, Err(fault.to_string()));
                }
                // In flight, apart from what is owed: the owed declaration
                // is replaced by this apply's end, never by its mark.
                state.in_flight = Some(declaration);
                let to_write = machine
                    .record_to_write()
                    .map_err(|fault| fault.to_string())
                    .and_then(|to_write| {
                        to_write.ok_or_else(|| "no record to write after the mark".to_string())
                    });
                let marks = machine.marked_rows().unwrap_or_default();
                (true, to_write.map(|to_write| (to_write, marks)))
            })
            .await
            .map_err(ExchangeApplyError::NotRecorded)?;
        let (was_marked, to_write) = marked;
        if !was_marked {
            // The declaration is still under way: its guard gives it up.
            return Err(ExchangeApplyError::NotRecorded(
                to_write
                    .err()
                    .unwrap_or_else(|| "the apply's mark was not made".to_string()),
            ));
        }
        // From here until an end of the write is noted: whatever ends this
        // apply, its mark does not stay "being written".
        under_way.ended = true;
        let mut write = WriteOfAnApply {
            owner: self,
            noted: false,
        };
        let prepared = match to_write {
            Ok((to_write, marks)) => {
                document_of(&to_write, &beside).map(|document| (document, marks))
            }
            Err(detail) => Err(detail),
        };
        let (document, marks) = match prepared {
            Ok(prepared) => prepared,
            Err(detail) => {
                write.ended(self.note_not_written().await);
                return Err(ExchangeApplyError::NotRecorded(detail));
            }
        };
        let marked: Vec<(String, u64)> = marks.iter().map(shown_key).collect();
        #[cfg(test)]
        let written = match self.write_ended_by_a_row_in_tests().await {
            Some(ended) => Err(ended),
            None => self.record.write(&document).await,
        };
        #[cfg(not(test))]
        let written = self.record.write(&document).await;
        match written {
            Ok(()) => {
                let swapped = self
                    .exchange(move |state, machine| {
                        let seats = seats_read_of(&read);
                        let swapped =
                            match pinned_while_begins_held(lookup.as_ref(), &seats, |now| {
                                machine
                                    .apply_written(&seats, now)
                                    .map(|_| ())
                                    .map_err(|fault| fault.to_string())
                            }) {
                                Ok(swapped) => swapped,
                                // The record is written and the swap was not
                                // made: the apply does not answer, and its
                                // mark is noted as a write of no known outcome.
                                Err(PinNotMade::SetBusy(mob)) => Err(format!(
                                    "the record is written; the host's mob set was busy and the \
                                 latest begin of the mob {mob} was not read, so the swap and \
                                 the pin were not made"
                                )),
                                Err(PinNotMade::NotAsked) => {
                                    Err("the numbers of the mobs' begins were not read".to_string())
                                }
                            };
                        if swapped.is_ok() {
                            state.beside = beside;
                            // This apply answered: nothing is in flight,
                            // and it ends what was owed before it.
                            state.in_flight = None;
                            state.lost_write = None;
                        }
                        swapped
                    })
                    .await
                    .and_then(|swapped| swapped);
                // A swap that could not be made leaves the mark to be
                // noted as a write of no known outcome.
                write.ended(swapped.is_ok());
                swapped.map_err(|detail| ExchangeApplyError::OutcomeNotKnown {
                    pending: marked,
                    detail,
                })
            }
            Err(RecordWriteError::NotWritten(detail)) => {
                write.ended(self.note_not_written().await);
                Err(ExchangeApplyError::NotRecorded(detail))
            }
            Err(RecordWriteError::OutcomeNotKnown(detail)) => {
                // The write ended: what it left stands until a declaration
                // is applied again, and is answered from as a reading. Its
                // declaration is the owed one from now on.
                let noted = self
                    .exchange(|state, machine| {
                        let noted = machine.write_outcome_not_known().is_ok();
                        if noted {
                            state.the_apply_in_flight_ended_unknown();
                        }
                        noted
                    })
                    .await
                    .unwrap_or(false);
                write.ended(noted);
                Err(ExchangeApplyError::OutcomeNotKnown {
                    pending: marked,
                    detail,
                })
            }
        }
    }

    /// Note the write of an apply as known not to have written. `true`
    /// where the machine took it. The apply is in flight no more: the
    /// record is as it was and that apply's answer is known. What was owed
    /// before it stays owed: "not recorded, nothing changed" says nothing
    /// of an earlier apply whose end is not known.
    async fn note_not_written(self: &Arc<Self>) -> bool {
        self.exchange(|state, machine| {
            let noted = machine.write_not_written().is_ok();
            if noted {
                state.in_flight = None;
            }
            noted
        })
        .await
        .unwrap_or(false)
    }

    /// Read the seat each member `table` declares has now, as `seats`
    /// reads it: what an apply does in front of its mark and its record's
    /// write, inside its section, for the table that stands once it
    /// answers. The members a row names as its acceptor are read, the
    /// members a row names as ones that may offer, and every member that
    /// the offering mob of a row of every member seats as active now (a
    /// member whose retirement is under way is not one). The number of
    /// each of those mobs' latest begin is read first, before the first
    /// seat, and is not held: the pin reads it again and compares
    /// ([`pinned_while_begins_held`]). A mob the host's mob set holds no
    /// number for has none here, and no seat of it is pinned.
    ///
    /// # Errors
    /// [`ExchangeApplyError::SeatsNotKnown`], with the mob and the member,
    /// at the first seat that could not be read. And, before any seat is
    /// read, [`ExchangeApplyError::BeginsNotRead`], with the mob and no
    /// member, where the mob set was busy and the number of that mob's
    /// latest begin was not read: a seat read then could not be told from
    /// a seat of an earlier load. Nothing was changed.
    async fn read_current_seats(
        &self,
        seats: &dyn SeatLookup,
        table: Option<&AppliedExchangeDeclaration>,
    ) -> Result<SeatsRead, ExchangeApplyError> {
        let named: Vec<_> = declared_acceptors(table).into_keys().collect();
        let offering: Vec<_> = declared_offerers(table).into_keys().collect();
        let whole: Vec<_> = mobs_whose_every_member_offers(table).into_keys().collect();
        let mobs: Vec<String> = named
            .iter()
            .chain(&offering)
            .map(|(mob, _)| mob.clone())
            .chain(whole.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut reads = Vec::new();
        seats.while_begins_held(&mobs, &mut |held| reads = held.to_vec());
        if let Some(mob) = busy_among(&mobs, &reads) {
            return Err(ExchangeApplyError::BeginsNotRead { mob });
        }
        let begins = begin_numbers(&mobs, &reads);
        let mut members = Vec::with_capacity(named.len());
        for (mob, member) in named {
            let side = DeclaredSide::Acceptor;
            let now = seat_read_for_an_apply(seats, side, &mob, &member).await?;
            members.push((mob, member, now));
        }
        let mut offerers = Vec::with_capacity(offering.len());
        for (mob, member) in offering {
            let side = DeclaredSide::Offerer;
            let now = seat_read_for_an_apply(seats, side, &mob, &member).await?;
            offerers.push((mob, member, now));
        }
        // Under a row that admits every member of its offering mob: the
        // members that mob seats as active now, and no other.
        for mob in whole {
            let seated = seats
                .seats_of(&mob)
                .await
                .map_err(
                    |SeatReadFailed { member }| ExchangeApplyError::SeatsNotKnown {
                        mob: mob.clone(),
                        member,
                    },
                )?;
            for (member, seat) in seated {
                let listed = offerers
                    .iter()
                    .any(|(of_mob, name, _)| *of_mob == mob && *name == member);
                if !listed {
                    offerers.push((mob.clone(), member, SeatNow::Seated(seat)));
                }
            }
        }
        offerers.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        Ok(SeatsRead {
            members,
            offerers,
            begins,
        })
    }

    /// Settle the withdrawn row `pair` of `generation`, once every order
    /// that was open under it is ended on both sides: computed over the
    /// record, as an apply is, and recorded before this answers. `sending`
    /// and `receiving` are what the host read of the two graphs' halves of
    /// the row. `Ok(false)` when no such withdrawn row stands in the
    /// record, or a graph the host read holds an open half of it. Its
    /// question to the machine, its read of the record, its write and its
    /// swap run as a task of the owner's own.
    ///
    /// # Errors
    /// [`ExchangeApplyError`]: nothing changed, except
    /// [`ExchangeApplyError::OutcomeNotKnown`]: the settle answers an error
    /// and never "settled"; it marks nothing, the row is not in force
    /// either way, and the next settle of that row reads the record and
    /// answers from it.
    pub async fn settle_withdrawn(
        self: &Arc<Self>,
        pair: &str,
        generation: u64,
        sending: WorkExchangeGraphReading,
        receiving: WorkExchangeGraphReading,
    ) -> Result<bool, ExchangeApplyError> {
        let section = tokio::spawn(Arc::clone(self).settle_section(
            pair.to_string(),
            generation,
            sending,
            receiving,
        ));
        section.await.unwrap_or_else(|error| {
            Err(ExchangeApplyError::OutcomeNotKnown {
                pending: self.pending(),
                detail: format!("the owner's task ended without an answer: {error}"),
            })
        })
    }

    async fn settle_section(
        self: Arc<Self>,
        pair: String,
        generation: u64,
        sending: WorkExchangeGraphReading,
        receiving: WorkExchangeGraphReading,
    ) -> Result<bool, ExchangeApplyError> {
        // No row stands under a name that is no pair id.
        let Ok(id) = pair_id(&pair) else {
            return Ok(false);
        };
        let key = WorkExchangeRowKey::new(id, generation);
        let _one_at_a_time = self.changes.lock().await;
        // May the settle begin? Asked before the record is read.
        let begun = {
            let _state = self.read_side();
            self.machine().settle_may_begin()
        };
        match begun {
            Ok(Ok(())) => {}
            Ok(Err(refusal)) => return Err(Self::refused(refusal, None)),
            Err(fault) => return Err(fault_before_a_write(&fault)),
        }
        self.read_the_record().await?;
        // The machine's leave to settle and the record it asks to be
        // written, in one hold. `true` first where the machine took the
        // settle. The guard that notes the write's end is armed before
        // that section: a section that ends with no answer after the
        // machine took the settle does not leave the machine settling.
        let mut write = WriteOfASettle {
            owner: &self,
            noted: false,
        };
        let shown = shown_key(&key);
        let asked = self
            .exchange(move |state, machine| {
                match machine.settle_withdrawn(&key, sending, receiving) {
                    Ok(Ok(())) => {}
                    Ok(Err(refusal)) => return (false, Ok(Err(refusal))),
                    Err(fault) => return (false, Err(fault.to_string())),
                }
                let to_write = machine
                    .record_to_write()
                    .map_err(|fault| fault.to_string())
                    .and_then(|to_write| {
                        to_write.ok_or_else(|| "no record to write for the settle".to_string())
                    });
                let mut beside = state.beside.clone();
                beside.remove(&shown);
                (true, to_write.map(|to_write| Ok((to_write, beside))))
            })
            .await
            .map_err(ExchangeApplyError::NotRecorded)?;
        let (settling, asked) = asked;
        // Where the machine gave no leave there is no write to note.
        write.noted = !settling;
        let (to_write, beside) = match asked {
            Ok(Ok(asked)) => asked,
            // The record holds no such withdrawn row, or a graph the host
            // read holds an open half of it: nothing is settled and nothing
            // was written.
            Ok(Err(
                WorkExchangeLifecycleRefusal::NoSuchWithdrawnRow
                | WorkExchangeLifecycleRefusal::HoldsOpenHalf,
            )) => return Ok(false),
            Ok(Err(WorkExchangeLifecycleRefusal::Unreadable)) => {
                return Err(ExchangeApplyError::Unreadable(self.unreadable_reason()));
            }
            Ok(Err(refusal)) => return Err(Self::refused(refusal, None)),
            Err(detail) => {
                // The machine took the settle and showed no record to
                // write: nothing was written.
                if settling {
                    write.noted = self
                        .exchange(|_, machine| {
                            machine
                                .settle_not_settled(WorkExchangeWriteEnd::NotWritten)
                                .is_ok()
                        })
                        .await
                        .unwrap_or(false);
                }
                return Err(ExchangeApplyError::NotRecorded(detail));
            }
        };
        // The row leaves the stored table and stands among the document's
        // settled rows.
        let written = match document_of(&to_write, &beside) {
            Ok(document) => self.record.write(&document).await,
            Err(detail) => Err(RecordWriteError::NotWritten(detail)),
        };
        match written {
            Ok(()) => {
                let settled = self
                    .exchange(move |state, machine| {
                        let settled = machine.settle_written().map_err(|fault| fault.to_string());
                        if settled.is_ok() {
                            state.beside = beside;
                        }
                        settled
                    })
                    .await
                    .and_then(|settled| settled);
                write.noted = settled.is_ok();
                settled
                    .map(|()| true)
                    .map_err(|detail| ExchangeApplyError::OutcomeNotKnown {
                        pending: Vec::new(),
                        detail,
                    })
            }
            Err(RecordWriteError::NotWritten(detail)) => {
                write.noted = self
                    .exchange(|_, machine| {
                        machine
                            .settle_not_settled(WorkExchangeWriteEnd::NotWritten)
                            .is_ok()
                    })
                    .await
                    .unwrap_or(false);
                Err(ExchangeApplyError::NotRecorded(detail))
            }
            Err(RecordWriteError::OutcomeNotKnown(detail)) => {
                write.noted = self
                    .exchange(|_, machine| {
                        machine
                            .settle_not_settled(WorkExchangeWriteEnd::OutcomeNotKnown)
                            .is_ok()
                    })
                    .await
                    .unwrap_or(false);
                Err(ExchangeApplyError::OutcomeNotKnown {
                    pending: Vec::new(),
                    detail,
                })
            }
        }
    }

    /// What is applied now, with the marks beside it.
    pub async fn view(&self) -> ExchangeView {
        self.view_now()
    }

    fn view_now(&self) -> ExchangeView {
        let state = self.read_side();
        let mut machine = self.machine();
        let applied = machine
            .record()
            .map_err(|fault| fault.to_string())
            .and_then(|record| applied_of(&record, &state.beside));
        let applied = match applied {
            Ok(applied) => applied,
            Err(detail) => {
                tracing::error!(
                    detail,
                    "the applied work order exchange table was not shown"
                );
                None
            }
        };
        let pending = machine
            .marked_rows()
            .unwrap_or_default()
            .iter()
            .map(shown_key)
            .collect();
        // An answer other than "declared" (not declared, a refusal, a fault
        // or one this release does not know) shows the run as not having
        // declared the table: no row is shown as admitting a use.
        let declared_in_this_run = matches!(
            machine.table_declared(),
            Ok(Ok(WorkExchangeTableAnswer::Declared { .. }))
        );
        ExchangeView {
            applied,
            pending,
            unreadable: state.unreadable.clone(),
            retention: self.record.retention(),
            launch: launch_of(machine.launch_standing()),
            declared_in_this_run,
        }
    }

    /// How the row `pair` of `generation` stands, as the machine answers
    /// it. The caller holds a side of the guard.
    fn answer_under_the_guard(&self, pair: &str, generation: u64) -> PairAnswer {
        // No row stands under a name that is no pair id.
        let Ok(id) = pair_id(pair) else {
            return PairAnswer::NotInForce;
        };
        let answered = self
            .machine()
            .row_standing(&WorkExchangeRowKey::new(id, generation));
        match answered {
            Ok(Ok(WorkExchangeRowAnswer::InForce { revision })) => PairAnswer::InForce { revision },
            Ok(Ok(WorkExchangeRowAnswer::Pending)) => PairAnswer::Unknown(PairUnknown::Pending),
            Ok(Ok(WorkExchangeRowAnswer::NotInForce)) => PairAnswer::NotInForce,
            // A fault, a refusal or an answer this release does not know:
            // nothing was read, so the row is not known, never "not in
            // force" and never "in force".
            other => {
                tracing::error!(pair, generation, answer = ?other, "a row's standing was not answered");
                PairAnswer::Unknown(PairUnknown::NotAnswered)
            }
        }
    }

    /// What `usage` of the row `pair` by the mob `mob` is answered, as the
    /// machine answers it: the row admits it; the row would admit it and an
    /// apply marked the row and has not swapped; or neither. One case is
    /// read from the machine's own facts beside its answer: a use the
    /// machine does not admit WHILE AN APPLY OF THIS RUN IS OWED
    /// ([`machine_owes_an_apply`]) is answered as not read. The table that
    /// use was judged by is one the owed apply is about to declare or to
    /// replace, so "no" would be a reading that was not made; the caller is
    /// told to ask again, and the answer ends with the apply that answers.
    /// It holds for every use alike (a member's own offer, its act on a
    /// half it received, the carrier's two). A use the machine admits stays
    /// admitted, and where no apply is owed nothing changes. The caller
    /// holds a side of the guard, whose state is `state`.
    fn use_under_the_guard(
        &self,
        state: &ExchangeState,
        mob: &str,
        pair: &str,
        usage: ExchangeUse<'_>,
    ) -> RowUse {
        // No row stands under a name that is no pair id.
        let Ok(id) = pair_id(pair) else {
            return RowUse::No;
        };
        let usage = match usage {
            ExchangeUse::Offers {
                member,
                seat,
                acceptor,
            } => WorkExchangeRowUse::Offers {
                member,
                seat: seat_of(seat),
                acceptor,
            },
            ExchangeUse::CarriedBack { member, acceptor } => {
                WorkExchangeRowUse::CarriedBack { member, acceptor }
            }
            ExchangeUse::CarriedIn { offerer } => WorkExchangeRowUse::CarriedIn { offerer },
            ExchangeUse::Holds { member, offerer } => WorkExchangeRowUse::Holds { member, offerer },
        };
        let mut machine = self.machine();
        let answered = machine.use_of(mob, &id, usage);
        match answered {
            Ok(Ok(WorkExchangeRowUseAnswer::Admitted { generation })) => {
                RowUse::Admitted(generation)
            }
            Ok(Ok(WorkExchangeRowUseAnswer::Undecided { generation })) => {
                RowUse::Undecided(generation)
            }
            Ok(Ok(WorkExchangeRowUseAnswer::NotAdmitted)) => {
                if machine_owes_an_apply(state, &mut machine) {
                    RowUse::NotAnswered
                } else {
                    RowUse::No
                }
            }
            // A fault, a refusal or an answer this release does not know:
            // nothing was read. The use is not answered: never admitted,
            // and not refused for good either.
            other => {
                tracing::error!(mob, pair, answer = ?other, "a use of a row was not answered");
                RowUse::NotAnswered
            }
        }
    }

    /// Project a single lifecycle answer unchanged. Only the handoff
    /// interprets that answer alongside an owed apply or a second pin.
    fn offer_reference(
        machine: &mut WorkExchangeLifecycle,
        mob: &str,
        member: &str,
    ) -> OfferAnswer {
        match machine.offer_to(mob, member) {
            Ok(Ok(WorkExchangeOfferAnswer::NotDeclared)) => OfferAnswer::NotDeclared,
            Ok(Ok(WorkExchangeOfferAnswer::AppliedInThisLoad(seat))) => {
                OfferAnswer::AppliedInThisLoad(member_seat_of(seat))
            }
            Ok(Ok(WorkExchangeOfferAnswer::NotApplied)) => OfferAnswer::NotApplied,
            Ok(Ok(WorkExchangeOfferAnswer::NotKnown)) => OfferAnswer::NotKnown,
            // A fault, a refusal or an answer this release does not know:
            // nothing was read, so the offer's standing is not known.
            other => {
                tracing::error!(mob, member, answer = ?other, "an offer's standing was not answered");
                OfferAnswer::NotKnown
            }
        }
    }

    /// The offering mob of the row `pair` of `generation`, where that row
    /// is the pair's row in force and lets `offerer` offer. The row's two
    /// mobs are read from the row. That it is the pair's row in force and
    /// lets the member offer is the answer to the accepting mob taking in
    /// that member's offer, whether or not an apply marked the row, and it
    /// is asked through the one answer every use is given
    /// ([`Self::use_under_the_guard`]): a "none" while an apply of this
    /// run is owed is a reading that was not made, here as there, also
    /// where the table holds no row of that generation. It does not say
    /// that the mob holds a member under that name. The caller holds a
    /// side of the guard, whose state is `state`.
    fn offering_mob_under_the_guard(
        &self,
        state: &ExchangeState,
        pair: &str,
        generation: u64,
        offerer: &str,
    ) -> OfferingMob {
        let Ok(id) = pair_id(pair) else {
            return OfferingMob::No;
        };
        let row = self.machine().row(&WorkExchangeRowKey::new(id, generation));
        let row = match row {
            Ok(Some(row)) => row,
            // The table holds no row of that generation: a reading, unless
            // an apply of this run is owed.
            Ok(None) => {
                let mut machine = self.machine();
                return if machine_owes_an_apply(state, &mut machine) {
                    OfferingMob::NotAnswered
                } else {
                    OfferingMob::No
                };
            }
            // A fault: nothing was read of the row.
            Err(_) => return OfferingMob::NotAnswered,
        };
        let taken_in = self.use_under_the_guard(
            state,
            &row.authority.accepting_mob,
            pair,
            ExchangeUse::CarriedIn { offerer },
        );
        match taken_in {
            RowUse::Admitted(at) | RowUse::Undecided(at) if at == generation => {
                OfferingMob::Named(row.authority.offering_mob)
            }
            RowUse::NotAnswered => OfferingMob::NotAnswered,
            // Not admitted with no apply owed, or admitted at another
            // generation: no row is named.
            _ => OfferingMob::No,
        }
    }

    /// A row may name a member by id or by name. Read both references
    /// and the owed apply under the same exchange guard. An id that is its
    /// own name has no second declaration to ask about.
    fn offer_facts_under_the_guard(
        &self,
        state: &ExchangeState,
        mob: &str,
        member: &str,
    ) -> OfferFacts {
        let mut machine = self.machine();
        let by_id = Self::offer_reference(&mut machine, mob, member);
        let by_name = crate::member_comms_id::work_order_member_name_of(member)
            .map_or(OfferAnswer::NotDeclared, |name| {
                Self::offer_reference(&mut machine, mob, &name)
            });
        OfferFacts {
            by_id,
            by_name,
            apply_owed: machine_owes_an_apply(state, &mut machine),
        }
    }

    /// How `member` of `mob` stands for a new offer: not declared, by the
    /// table that was read; applied in this load, with the seat the apply
    /// pinned; not applied, which is also the answer when the owner cannot
    /// tell in a state that stands; or not known, in a state that passes
    /// (an apply that names a new acceptor in `mob` is inside its record's
    /// write; an apply of this run is still owed and no apply pinned the
    /// member; or the member is pinned under a table this run did not
    /// declare).
    ///
    /// `member` is the member id a key holds, or the text a row holds: the
    /// rows are asked under the member id and under the name that names
    /// the same member, so the answer is the one for that member whichever
    /// of the two its host declared
    /// ([`Self::offer_facts_under_the_guard`]).
    pub(crate) fn offer_facts(&self, mob: &str, member: &str) -> OfferFacts {
        self.offer_facts_under_the_guard(&self.read_side(), mob, member)
    }

    #[cfg(test)]
    pub fn offer_answer(&self, mob: &str, member: &str) -> OfferAnswer {
        self.offer_facts(mob, member).standing()
    }

    /// Run `operation` exactly once with the answer for `member` of `mob`
    /// ([`Self::offer_facts`]),
    /// under the guard's read side: no apply's mark, no swap, no pin and no
    /// load's forgetting is made while the operation is inside. Nothing is
    /// awaited inside, and the operation takes no part of this owner.
    // Nothing outside this module's rows calls it yet.
    #[allow(dead_code)]
    pub fn while_offer_answered<T>(
        &self,
        mob: &str,
        member: &str,
        operation: impl FnOnce(OfferAnswer) -> T,
    ) -> T {
        let state = self.read_side();
        let answer = self
            .offer_facts_under_the_guard(&state, mob, member)
            .standing();
        operation(answer)
    }

    /// Run `operation` exactly once under the guard's read side, with the
    /// answers as they stand under it: no apply's mark, no swap, no pin and
    /// no load's forgetting is made while the operation is inside, so every
    /// answer it reads stays what it read. Nothing is awaited inside, and
    /// the operation takes no other part of this owner.
    pub fn while_reading<T>(&self, operation: impl FnOnce(&ExchangeReading<'_>) -> T) -> T {
        let reading = ExchangeReading {
            owner: self,
            held: self.read_side(),
        };
        operation(&reading)
    }

    /// The mob `mob` was loaded: every seat an apply pinned for a member of
    /// it is forgotten, so each declared member of it takes no new offer
    /// until an apply made in this load. It waits for every operation then
    /// inside the read side; a caller on a runtime worker goes through a
    /// blocking section.
    pub fn mob_loaded(&self, mob: &str) {
        let _state = self.write_side();
        match self.machine().mob_loaded(mob) {
            Ok(Ok(())) => {}
            other => {
                tracing::error!(mob, answer = ?other, "a mob's load was not taken by the exchange");
            }
        }
    }

    /// A load of the mob `mob` began: the mob set asked the host for the
    /// mob's wiring, and the mob does not run yet. Every seat an apply
    /// pinned for a member of it is forgotten here already, as it is once
    /// the mob is loaded ([`Self::mob_loaded`]): from a load's begin on no
    /// member of the mob is offered to or offers on a mark of the load
    /// before, and an offer is refused as not applied until an apply made
    /// in the new load. The owner counts nothing here: that an answer read
    /// from what the mob stored is not held across a load is told by the
    /// number of the mob's latest begin, which the host's mob set keeps
    /// ([`SeatLookup::while_begins_held`]). It waits for every operation
    /// then inside the read side.
    pub fn mob_load_began(&self, mob: &str) {
        let _state = self.write_side();
        match self.machine().mob_load_began(mob) {
            Ok(Ok(())) => {}
            other => {
                tracing::error!(
                    mob,
                    answer = ?other,
                    "the begin of a mob's load was not taken by the exchange"
                );
            }
        }
    }

    /// Whether the launch's declaration stands as the applied one: the
    /// launch applied it, or carried the applied one, and no apply at run
    /// time has put another revision in its place. The answer is the
    /// lifecycle machine's. It marks no member: every load of a mob begins
    /// with no member of it marked, and a mark comes only from the
    /// operator's apply to the seat a member holds in that load
    /// ([`Self::apply_to_current_seats`]).
    pub fn launch_declaration_stands(&self) -> bool {
        let _state = self.read_side();
        // Only the machine's "it stands" shows the launch's declaration as
        // standing. "It does not stand", a refusal (a run that is not
        // open), a fault and an answer this release does not know all read
        // as not standing: nothing is shown for what was not answered.
        matches!(self.machine().launch_declaration_stands(), Ok(Ok(true)))
    }

    /// The generation at which the row `pair` in force admits `usage` by
    /// the mob `mob` of this host, read now; `None` for every use the
    /// machine does not answer as admitted.
    // Only this module's rows call it: the host asks one held reading for
    // the three answers (`ExchangeReading::use_of`).
    #[allow(dead_code)]
    pub fn generation_for(&self, mob: &str, pair: &str, usage: ExchangeUse<'_>) -> Option<u64> {
        match self.use_of(mob, pair, usage) {
            RowUse::Admitted(generation) => Some(generation),
            _ => None,
        }
    }

    /// What `usage` of the row `pair` by the mob `mob` is answered, read
    /// now; see the same under a held read ([`ExchangeReading::use_of`]).
    // Only this module's rows call it: the host asks under a held reading.
    #[allow(dead_code)]
    pub fn use_of(&self, mob: &str, pair: &str, usage: ExchangeUse<'_>) -> RowUse {
        let state = self.read_side();
        self.use_under_the_guard(&state, mob, pair, usage)
    }

    /// The offering mob of the row `pair` of `generation`, where it is the
    /// pair's row in force and lets `offerer` offer: it names that member,
    /// or admits every member of its offering mob. "No" where no such row
    /// is in force or it lets no such member offer; "not answered" where
    /// that was not read, which a "none" is while an apply of this run is
    /// owed. It does not say that the mob holds a member under that name.
    pub fn offering_mob(&self, pair: &str, generation: u64, offerer: &str) -> OfferingMob {
        let state = self.read_side();
        self.offering_mob_under_the_guard(&state, pair, generation, offerer)
    }

    /// The rows between two mobs of this host that the host acts under,
    /// each as the id, the generation, the offering mob with who of it may
    /// offer (the members the row names, or every member), and the
    /// accepting mob with its member. `in_force`: the rows in force the
    /// machine answers as in force to this run (the run declared the table
    /// and no apply is changing the row). Otherwise: the withdrawn rows the
    /// machine answers that the host may end an open half of. Which rows
    /// those are is the machine's answer for each row; that a row lies
    /// between two different mobs of this host is read from the row.
    fn rows_the_host_acts_under(&self, in_force: bool) -> Vec<CarriedRow> {
        let state = self.read_side();
        let mut machine = self.machine();
        let Ok(record) = machine.record() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for row in &record.rows {
            let stands_in_force = matches!(row.standing, WorkExchangeTableStanding::InForce);
            let stands_withdrawn =
                matches!(row.standing, WorkExchangeTableStanding::Withdrawn { .. });
            if (in_force && !stands_in_force) || (!in_force && !stands_withdrawn) {
                continue;
            }
            let key = row.key();
            // Any answer but the one asked for (another answer, a refusal,
            // a fault, one this release does not know) leaves the row out:
            // the host acts under no row the machine did not name.
            let acts = if in_force {
                matches!(
                    machine.row_standing(&key),
                    Ok(Ok(WorkExchangeRowAnswer::InForce { .. }))
                )
            } else {
                matches!(machine.sever_may_be_asked(&key), Ok(Ok(true)))
            };
            if !acts {
                continue;
            }
            let authority = &row.authority;
            if authority.route != WorkExchangeRowRoute::SameHost
                || authority.offering_mob == authority.accepting_mob
            {
                continue;
            }
            let offerers = match &authority.offerers {
                WorkExchangeRowOfferers::Members(members) => {
                    CarriedOfferers::Named(members.iter().cloned().collect())
                }
                WorkExchangeRowOfferers::EveryMember => CarriedOfferers::EveryMember,
                // The pair itself, or offerers this release does not know:
                // not a row this host carries.
                _ => continue,
            };
            let shown = shown_key(&key);
            let content = state.beside.get(&shown).cloned().unwrap_or_default();
            rows.push(CarriedRow {
                pair: shown.0,
                label: content.label,
                generation: row.generation,
                offerer_mob: authority.offering_mob.clone(),
                offerers,
                acceptor_mob: authority.accepting_mob.clone(),
                acceptor: authority.acceptor.clone(),
                disclose: content.disclose,
            });
        }
        rows
    }

    /// The rows in force between two mobs of this host: what the host
    /// carries orders under. A table this run did not declare carries
    /// nothing, and neither does a row an apply is changing.
    pub fn carried_rows(&self) -> Vec<CarriedRow> {
        self.rows_the_host_acts_under(true)
    }

    /// The WITHDRAWN rows between two mobs of this host, as
    /// [`Self::carried_rows`] gives the rows in force: the host removed
    /// each, or declared its id again with other parties, and every order
    /// still open under it is owed an end on both sides
    /// ([`Self::settle_withdrawn`] settles the row after that).
    pub fn withdrawn_rows(&self) -> Vec<CarriedRow> {
        self.rows_the_host_acts_under(false)
    }

    /// The applied table and the offering marks the machine holds, for the
    /// host's own list of the members that may offer: the table with the
    /// content beside its rows, the seats an apply marked for the members
    /// that may offer, and whether the machine owes an apply of this run
    /// its pin ([`machine_owes_an_apply`]).
    fn table_and_offering_marks(
        &self,
    ) -> (
        Option<AppliedExchangeDeclaration>,
        BTreeMap<(String, String), MemberSeat>,
        bool,
    ) {
        let state = self.read_side();
        let mut machine = self.machine();
        let table = machine
            .record()
            .ok()
            .and_then(|record| applied_of(&record, &state.beside).ok().flatten());
        let marks = machine
            .offering_marks()
            .unwrap_or_default()
            .into_iter()
            .map(|mark| {
                (
                    (mark.member.mob, mark.member.name),
                    member_seat_of(mark.seat),
                )
            })
            .collect();
        let pin_owed = machine_owes_an_apply(&state, &mut machine);
        (table, marks, pin_owed)
    }

    /// The members of mobs of this host that may offer under a row IN
    /// FORCE, and how each stands in this load: every member such a row
    /// names, marked or not; and, for a row in force that admits every
    /// member of its offering mob, the members an apply marked in this
    /// load. Such a row names nobody, so a member of its mob with no mark
    /// is not listed. A member only a withdrawn row lets offer is not
    /// listed, marked or not: it offers nothing under that row. While an
    /// apply of this run is still owed, every listed member stands as not
    /// known: the list does not say by which seat an offer of the member
    /// would be judged, and the door answers each offer. For the host's
    /// own read.
    pub fn declared_offerers(&self) -> Vec<DeclaredMember> {
        let (table, marks, pin_owed) = self.table_and_offering_marks();
        let standing_of = |seat: Option<&MemberSeat>| match seat {
            _ if pin_owed => MemberStanding::NotKnown,
            Some(seat) => MemberStanding::Pinned(*seat),
            None => MemberStanding::NotPinned,
        };
        let mut listed: Vec<DeclaredMember> = offerers_in_force(table.as_ref())
            .into_iter()
            .map(|((mob, member), pairs)| {
                let key = (mob, member);
                let standing = standing_of(marks.get(&key));
                DeclaredMember {
                    mob: key.0,
                    member: key.1,
                    pairs,
                    standing,
                }
            })
            .collect();
        let whole = mobs_whose_every_member_offers_in_force(table.as_ref());
        for ((mob, member), seat) in &marks {
            let Some(pairs) = whole.get(mob) else {
                continue;
            };
            match listed
                .iter_mut()
                .find(|named| named.mob == *mob && named.member == *member)
            {
                Some(named) => {
                    for pair in pairs {
                        if !named.pairs.contains(pair) {
                            named.pairs.push(pair.clone());
                        }
                    }
                }
                None => listed.push(DeclaredMember {
                    mob: mob.clone(),
                    member: member.clone(),
                    pairs: pairs.clone(),
                    standing: standing_of(Some(seat)),
                }),
            }
        }
        listed.sort_by(|a, b| (&a.mob, &a.member).cmp(&(&b.mob, &b.member)));
        listed
    }

    /// The members of mobs of this host that a row IN FORCE names as its
    /// acceptor, and how each stands in this load. A member only a
    /// withdrawn row names is not listed: an offer to it is answered as not
    /// declared. Each member's standing is what an offer to it would be
    /// answered, by the one function that answers the offer's commit, under
    /// one hold of the read side: "applied in this load" is the pinned
    /// seat, "not known" is not known, and every other answer is not
    /// pinned. It is the member's answer, whichever text the row names it
    /// by ([`Self::offer_facts_under_the_guard`]): a member that
    /// one row names by its name and another by its member id stands the
    /// same in both, as an offer to it is answered once. For the host's own
    /// read.
    pub fn declared_members(&self) -> Vec<DeclaredMember> {
        let state = self.read_side();
        let table = {
            let machine = self.machine();
            machine
                .record()
                .ok()
                .and_then(|record| applied_of(&record, &state.beside).ok().flatten())
        };
        acceptors_in_force(table.as_ref())
            .into_iter()
            .map(|((mob, member), pairs)| {
                let answer = {
                    let seated_as = crate::member_comms_id::work_order_acceptor_member_id(&member);
                    self.offer_facts_under_the_guard(&state, &mob, &seated_as)
                        .standing()
                };
                let standing = match answer {
                    OfferAnswer::AppliedInThisLoad(seat) => MemberStanding::Pinned(seat),
                    OfferAnswer::NotKnown => MemberStanding::NotKnown,
                    OfferAnswer::NotApplied | OfferAnswer::NotDeclared => MemberStanding::NotPinned,
                };
                DeclaredMember {
                    mob,
                    member,
                    pairs,
                    standing,
                }
            })
            .collect()
    }

    /// What the check answers for the row `pair` of `generation`: in force
    /// with the applied revision; not in force; or unknown, when an apply
    /// marked the row and has not swapped. A candidate launch, a stored
    /// declaration that could not be read and a table this run did not
    /// declare put no row in force: the check answers each state as every
    /// use of a row is answered.
    // Nothing outside this module's rows calls it yet.
    #[allow(dead_code)]
    pub fn pair_state(&self, pair: &str, generation: u64) -> PairAnswer {
        let _state = self.read_side();
        self.answer_under_the_guard(pair, generation)
    }

    /// Run `operation` exactly once, under the guard's read side, when the
    /// row `pair` of `generation` is in force to this run
    /// ([`Self::pair_state`]), and answer its own result
    /// with the applied revision. No apply's mark and no swap is made while
    /// the operation is inside: an apply waits for it. Nothing is awaited
    /// inside, and the operation takes no part of this owner: entered again
    /// under a waiting apply it would wait on itself. Dark: no port calls
    /// it.
    ///
    /// # Errors
    /// The check's other answers: the operation was not run.
    // Nothing outside this module's rows calls it yet.
    #[allow(dead_code)]
    pub fn while_in_force<T>(
        &self,
        pair: &str,
        generation: u64,
        operation: impl FnOnce() -> T,
    ) -> Result<(T, u64), PairAnswer> {
        let _state = self.read_side();
        match self.answer_under_the_guard(pair, generation) {
            PairAnswer::InForce { revision } => Ok((operation(), revision)),
            other => Err(other),
        }
    }
}

/// The exchange as it stands under the guard's read side, for as long as
/// this value lives ([`WorkOrderExchange::while_reading`]). Each answer is
/// the machine's, asked under this one hold: no step of the machine is
/// made between two of them.
pub struct ExchangeReading<'a> {
    owner: &'a WorkOrderExchange,
    /// The hold itself, which stands until this value is dropped, and the
    /// owner's state under it.
    held: std::sync::RwLockReadGuard<'a, ExchangeState>,
}

impl ExchangeReading<'_> {
    /// [`WorkOrderExchange::offer_facts`], under this read: the member is
    /// asked about under its member id and under the name that names it,
    /// in this one hold.
    pub fn offer_answer(&self, mob: &str, member: &str) -> OfferAnswer {
        self.owner
            .offer_facts_under_the_guard(&self.held, mob, member)
            .standing()
    }

    /// [`WorkOrderExchange::generation_for`], under this read.
    // Only this module's rows call it: the host asks `use_of`, which also
    // tells a row an apply is changing from a row that admits nothing.
    #[allow(dead_code)]
    pub fn generation_for(&self, mob: &str, pair: &str, usage: ExchangeUse<'_>) -> Option<u64> {
        match self.use_of(mob, pair, usage) {
            RowUse::Admitted(generation) => Some(generation),
            _ => None,
        }
    }

    /// [`WorkOrderExchange::use_of`], under this read: the answers come
    /// from this one reading.
    pub fn use_of(&self, mob: &str, pair: &str, usage: ExchangeUse<'_>) -> RowUse {
        self.owner.use_under_the_guard(&self.held, mob, pair, usage)
    }

    /// [`WorkOrderExchange::offering_mob`], under this read: the offering
    /// mob of the row this same reading admits a use under.
    pub fn offering_mob(&self, pair: &str, generation: u64, offerer: &str) -> OfferingMob {
        self.owner
            .offering_mob_under_the_guard(&self.held, pair, generation, offerer)
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[path = "work_order_exchange_tests.rs"]
mod tests;
