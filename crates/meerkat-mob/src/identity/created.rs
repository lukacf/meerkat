//! Store-owned identity entries: the row an identity keeps in Core's identity
//! store when that store is the identity's one durable owner (its custody),
//! the declared spec the row holds, how the identity entered the store and
//! under what consent, and the receipts of the changes that write it.
//!
//! An identity has one durable owner. A roster-owned identity's desired
//! record is its host's roster, and the host declares it again at each
//! apply; a store-owned identity's desired record is its row here (schema
//! version 2, in the identity store's intents table beside the host-adopted
//! identity intents of version 1). Custody decides only where the record
//! lives, which recovery reads it at a start, which writer persists a change
//! of it, and the name reservations (a removal's tombstone, an unreadable
//! row): never the identity's profile, labels, grants or wiring, which come
//! from its profile and the host's build as for any member. Its tools come
//! from there too, with one thing a store-owned identity's row alone can
//! hold: tool overrides ([`IdentityToolOverrides`]), which switch tool
//! families on for that one identity and which Core applies, at every
//! build of its member, to the profile that build resolved.
//!
//! The row's format is its gate: every type here refuses a field it does
//! not know, and the row's authority digest seals all of it, so a row a
//! later build wrote reads unreadable for its identity alone
//! ([`CreatedIdentityObservation::Unreadable`]), never as something else.

use std::collections::{BTreeMap, BTreeSet};

use meerkat_core::approval::decision::ConsentProvenance;
use meerkat_core::{ContentInput, SessionId};
use serde::{Deserialize, Serialize};

use super::{IdentityIntentError, sha256_digest, validate_identity, validate_text};
use crate::ids::{AgentIdentity, MobId, ProfileName};

/// The schema version of a store-owned identity's row in the identity
/// store's intents table. A version 1 row there is a host-adopted identity
/// intent ([`super::IdentityIntentRecord`]).
pub const CREATED_IDENTITY_SCHEMA_VERSION: u32 = 2;

/// The schema version of an identity change's receipt
/// ([`IdentityChangeReceipt`]).
pub const IDENTITY_CHANGE_RECEIPT_SCHEMA_VERSION: u32 = 1;

/// The most identities one change commits: one store transaction, all or
/// nothing. A larger create is refused before anything is written.
pub const IDENTITY_CHANGE_BATCH_MAX: usize = 256;

/// The canonical digest of a JSON value: SHA-256 over its JSON with object
/// keys sorted, as `sha256:<hex>`. Equal values have equal digests, whatever
/// the order their maps were built in.
fn canonical_json_digest(value: &serde_json::Value) -> Result<String, IdentityIntentError> {
    fn write(value: &serde_json::Value, out: &mut String) -> Result<(), IdentityIntentError> {
        let scalar = |value: &serde_json::Value| {
            serde_json::to_string(value)
                .map_err(|error| IdentityIntentError::Serialization(error.to_string()))
        };
        match value {
            serde_json::Value::Object(map) => {
                let mut entries: Vec<_> = map.iter().collect();
                entries.sort_by_key(|(key, _)| *key);
                out.push('{');
                for (index, (key, item)) in entries.into_iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    out.push_str(
                        &serde_json::to_string(key).map_err(|error| {
                            IdentityIntentError::Serialization(error.to_string())
                        })?,
                    );
                    out.push(':');
                    write(item, out)?;
                }
                out.push('}');
            }
            serde_json::Value::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    write(item, out)?;
                }
                out.push(']');
            }
            other => out.push_str(&scalar(other)?),
        }
        Ok(())
    }
    let mut canonical = String::new();
    write(value, &mut canonical)?;
    Ok(sha256_digest(canonical.as_bytes()))
}

/// Whether an identity accepts a host's send, or only its dispatch. Recorded
/// with the spec; the host's delivery surface reads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IdentityAddressability {
    #[default]
    Addressable,
    InternalOnly,
}

/// A tool family of a profile's tool configuration that an identity's spec
/// may name in its tool overrides ([`IdentityToolOverrides`]): a switch of
/// [`crate::profile::ToolConfig`], under the name that switch has there.
///
/// Families order by their names, which is the order a spec writes them
/// in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IdentityToolFamily {
    /// The built-in tools.
    Builtins,
    /// The shell tools.
    Shell,
    /// The comms tools. No identity switches them: a member is not built
    /// without them.
    Comms,
    /// The memory tools.
    Memory,
    /// The WorkGraph tools.
    Workgraph,
    /// The mob tools. No identity switches them on: they come with spawn
    /// authority over the mob's profiles.
    Mob,
    /// The schedule tools.
    Schedule,
    /// The image generation tools.
    ImageGeneration,
}

impl IdentityToolFamily {
    /// Whether the mob of `definition` offers this family to an identity's
    /// enable: the one rule a build of a store-owned identity's member asks
    /// before it takes its row's enable of the family. The shell, the image
    /// generation and the WorkGraph families are offered while a profile of
    /// the definition has them on, or is bound by reference to a realm
    /// profile, whose configuration is not read here. Every other family is
    /// offered by every definition.
    pub(crate) fn offered_by(self, definition: &crate::definition::MobDefinition) -> bool {
        let a_profile_has = |on: fn(&crate::profile::ToolConfig) -> bool| {
            definition
                .profiles
                .values()
                .any(|binding| binding.as_inline().is_none_or(|profile| on(&profile.tools)))
        };
        match self {
            Self::Shell => a_profile_has(|tools| tools.shell),
            Self::ImageGeneration => a_profile_has(|tools| tools.image_generation),
            Self::Workgraph => a_profile_has(|tools| tools.workgraph),
            Self::Builtins | Self::Comms | Self::Memory | Self::Mob | Self::Schedule => true,
        }
    }

    /// Every family, in the order a profile's tool configuration lists its
    /// switches. A slice, not an array of a fixed length: the enum may gain
    /// a family, and the list then grows without changing its type.
    pub const ALL: &[Self] = &[
        Self::Builtins,
        Self::Shell,
        Self::Comms,
        Self::Memory,
        Self::Workgraph,
        Self::Mob,
        Self::Schedule,
        Self::ImageGeneration,
    ];

    /// The family's name: the name of its switch in a profile's tool
    /// configuration (`builtins`, `shell`, `image_generation`, ...), and
    /// its key in a spec's stored form.
    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::Builtins => "builtins",
            Self::Shell => "shell",
            Self::Comms => "comms",
            Self::Memory => "memory",
            Self::Workgraph => "workgraph",
            Self::Mob => "mob",
            Self::Schedule => "schedule",
            Self::ImageGeneration => "image_generation",
        }
    }

    /// The family named `token`; `None` for a name that is no family.
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|family| family.token() == token)
    }
}

impl Ord for IdentityToolFamily {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.token().cmp(other.token())
    }
}

impl PartialOrd for IdentityToolFamily {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// One family's override in an identity's spec: on, whatever the identity's
/// profile says. A family that follows the profile has no override.
///
/// The type has no value that takes a family away from what a profile
/// gives: no spec, row, export or request can hold one, whichever writer
/// builds it, and a stored value that names one (`disable`) does not
/// decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IdentityToolSwitch {
    /// The identity's member mounts the family.
    Enable,
}

impl IdentityToolSwitch {
    /// The switch's name: `enable`.
    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::Enable => "enable",
        }
    }

    /// The switch named `token`; `None` for any other word.
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "enable" => Some(Self::Enable),
            _ => None,
        }
    }
}

/// The feature a write names when it is refused for a tool choice while
/// the gate on tool choices is closed ([`IdentityToolChoiceGate`]): the
/// `feature` of the refusal `unsupported`.
pub const IDENTITY_TOOL_CHOICE_NOT_TAKEN: &str = "tool_choices_not_taken_by_this_build";

/// Whether a write may give a store-owned identity a tool choice of its
/// own, change the one its row holds, or take it back
/// ([`CreatedIdentitySpec::tool_overrides`]): the gate each of the four
/// writers of a row asks (a create, an update, an adoption from a roster's
/// spec, an import).
///
/// It is closed wherever it is not opened, and no shipped source of this
/// crate opens it: this crate judges no writer. [`Self::closed`] is the
/// default, and no stored or sent form decodes into the type. A host that
/// has judged a writer makes an open gate for that one write with
/// [`Self::single_tools`] or [`Self::whole`], which every build of the
/// crate holds. A third constructor of an open gate,
/// `opened_for_a_test_target`, is for the fixtures of a test target: it is
/// compiled into this crate's own tests and into a build that turns the
/// crate's
/// `test-support` feature on. That feature is one of the repository's
/// listed test-only features (`scripts/non-shipping-features.json`), and
/// by that list the build generator refuses a published crate that asks
/// for one outside its dev-dependencies and leaves it out of the release
/// configuration, and a release check fails when one reaches a release
/// binary's build graph. A build of the whole workspace does compile it,
/// since a test package that is never published asks for the feature.
/// Whether a given binary was built without it is a fact of that build,
/// which nothing here reads. A closed gate refuses the write
/// `unsupported`
/// ([`IDENTITY_TOOL_CHOICE_NOT_TAKEN`]) with nothing written. A write that
/// leaves the row's choice as it is asks nothing of the gate: a create of
/// an identity that follows its profile, and an update whose spec holds
/// the choice the row holds.
///
/// A host that has judged the writer opens it for that one write, as far
/// as its judgment goes: for single tools alone ([`Self::single_tools`]),
/// or for the whole choice ([`Self::whole`]). This crate judges no writer
/// and opens the gate nowhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct IdentityToolChoiceGate {
    admits: GateAdmits,
}

/// How far a gate on tool choices is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum GateAdmits {
    /// No change of a row's choice.
    #[default]
    Nothing,
    /// A change of the single tools a row adds; its families as they are.
    SingleTools,
    /// Every change of a row's choice.
    Everything,
}

impl IdentityToolChoiceGate {
    /// The gate, closed: a write that would change a row's tool choice is
    /// refused.
    #[must_use]
    pub const fn closed() -> Self {
        Self {
            admits: GateAdmits::Nothing,
        }
    }

    /// The gate, open for the single tools a row adds
    /// ([`IdentityToolOverrides::tools`]) and for nothing else: a write
    /// may add single tools and hand them back, and must leave the row's
    /// families as they are. For a write whose writer the host found to
    /// hold each unit the write adds.
    #[must_use]
    pub const fn single_tools() -> Self {
        Self {
            admits: GateAdmits::SingleTools,
        }
    }

    /// The gate, open for the whole choice, a family's enable included.
    /// For a write whose writer the host found to hold everything the host
    /// makes available.
    #[must_use]
    pub const fn whole() -> Self {
        Self {
            admits: GateAdmits::Everything,
        }
    }

    /// The gate, open: for the fixtures of a test target. It is compiled
    /// into this crate's own tests and into a build that turns the
    /// `test-support` feature on. The source guard of this crate's row
    /// tests reads this crate's shipped sources for a use of it; a crate
    /// that uses this one holds a guard of its own, or none.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub const fn opened_for_a_test_target() -> Self {
        Self {
            admits: GateAdmits::Everything,
        }
    }

    /// Whether the gate is closed.
    #[must_use]
    pub const fn is_closed(self) -> bool {
        matches!(self.admits, GateAdmits::Nothing)
    }

    /// Whether the gate lets through a write that leaves a row with the
    /// tool choice `after` where the row holds `before` (`None` for a row
    /// the write makes): a gate open for the whole choice lets every write
    /// through; one open for single tools lets through a write that leaves
    /// the row's families as they are (none, for a new row); a closed one
    /// only a write that leaves the choice as it is, which for a new row
    /// is no choice at all.
    #[must_use]
    pub fn admits(
        self,
        before: Option<&IdentityToolOverrides>,
        after: &IdentityToolOverrides,
    ) -> bool {
        match self.admits {
            GateAdmits::Everything => true,
            GateAdmits::SingleTools => before.map_or_else(
                || after.families.is_empty(),
                |before| before.families == after.families,
            ),
            GateAdmits::Nothing => {
                before.map_or_else(|| after.is_inherit(), |before| before == after)
            }
        }
    }
}

/// The tool families one identity switches on whatever its profile gives:
/// a member of its spec ([`CreatedIdentitySpec::tool_overrides`]). A family
/// it does not name follows the identity's profile, at every build of its
/// member and after every later edit of the profile. The empty value
/// follows the profile in everything and is written nowhere.
///
/// Beside whole families it may add single tools ([`Self::tools`]): each
/// one tool the identity has in addition to whatever its profile gives. A
/// tool it adds is mounted without the rest of its family where the
/// profile does not give that family; where the profile gives the family,
/// the addition changes nothing and stays in the record. Nothing in the
/// value takes a tool away from what a profile gives.
///
/// Its stored form is `{"families": {"<family>": "enable"}, "tools":
/// ["<tool>", ...]}`: the families by their names
/// ([`IdentityToolFamily::token`]) in the order of those names, the tools
/// by their names in ascending order, each member written only when it
/// holds something. A stored value that names neither a family nor a tool
/// is refused on read, as is one with another key, another switch, an
/// empty tool name or tools out of order or repeated: the member has one
/// spelling.
///
/// An override lifts no lock: a profile's deny list, its read-only flag
/// and its tool grant gate are joined in from the role's current profile at
/// every build, whatever the overrides say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct IdentityToolOverrides {
    // A map to a switch type that has one value: kept as a map because the
    // stored form is `{"families": {"<family>": "enable"}}`, unchanged, so
    // a row written before reads as it did and a `disable` is an unknown
    // variant, not a new shape.
    #[allow(clippy::zero_sized_map_values)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    families: BTreeMap<IdentityToolFamily, IdentityToolSwitch>,
    // The single tools the identity adds, by name.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    tools: BTreeSet<String>,
}

impl<'de> Deserialize<'de> for IdentityToolOverrides {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Stored {
            // The stored form's own shape (see the member above).
            #[allow(clippy::zero_sized_map_values)]
            #[serde(default)]
            families: BTreeMap<IdentityToolFamily, IdentityToolSwitch>,
            #[serde(default)]
            tools: Vec<String>,
        }
        let Stored { families, tools } = Stored::deserialize(deserializer)?;
        if families.is_empty() && tools.is_empty() {
            return Err(serde::de::Error::custom(
                "a spec that overrides no tool family and adds no tool carries no \
                 tool_overrides member",
            ));
        }
        if tools.iter().any(String::is_empty) {
            return Err(serde::de::Error::custom("an added tool has an empty name"));
        }
        if tools.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(serde::de::Error::custom(
                "the added tools are written once each, in ascending order of their names",
            ));
        }
        Ok(Self {
            families,
            tools: tools.into_iter().collect(),
        })
    }
}

/// The tool families whose tools an identity may add one by one
/// ([`IdentityToolOverrides::tools`]), each with the vocabularies of the
/// build whose tools are added so: the task and the utility tools of the
/// built-in family alone. A tool of any other family is added with its
/// family or not at all, and so are the other tools the built-in switch
/// can mount ([`meerkat::BUILTINS_SWITCH_TOOL_FAMILIES`]: the skill tools
/// and the model switch tool), which come with the whole family only.
const SINGLE_TOOL_FAMILIES: &[(IdentityToolFamily, &[&str])] =
    &[(IdentityToolFamily::Builtins, &["tasks", "utility"])];

/// The vocabularies of the build that each family an identity's overrides
/// may switch on can mount. The built-in family's are every vocabulary its
/// switch can mount, the facade's own list: the deny names of a single
/// tool's addition and the names kept from a child are both read from
/// here, so neither leaves out a tool the switch brings. The comms and the
/// mob families are not listed: no override switches them.
const FAMILY_VOCABULARIES: &[(IdentityToolFamily, &[&str])] = &[
    (
        IdentityToolFamily::Builtins,
        meerkat::BUILTINS_SWITCH_TOOL_FAMILIES,
    ),
    (IdentityToolFamily::Shell, &["shell"]),
    (IdentityToolFamily::Memory, &["memory"]),
    (IdentityToolFamily::Workgraph, &["workgraph"]),
    (IdentityToolFamily::Schedule, &["schedule"]),
    (IdentityToolFamily::ImageGeneration, &["image_generation"]),
];

/// The names of every tool the switch of `family` can mount: the switch
/// names of each of its vocabularies ([`FAMILY_VOCABULARIES`],
/// [`meerkat::tool_family_switch_names`]). A tool a build mounts outside
/// its family's switch (`memory_handover`, with the compactor) is not among
/// them: no switch brings it and none keeps it from a child. None for a
/// family no override switches.
fn family_switch_names(family: IdentityToolFamily) -> Vec<&'static str> {
    FAMILY_VOCABULARIES
        .iter()
        .filter(|(listed, _)| *listed == family)
        .flat_map(|(_, vocabularies)| vocabularies.iter())
        .filter_map(|vocabulary| meerkat::tool_family_switch_names(vocabulary))
        .flatten()
        .collect()
}

/// Whether `tools` has `family` on.
fn family_on(tools: &crate::profile::ToolConfig, family: IdentityToolFamily) -> bool {
    match family {
        IdentityToolFamily::Builtins => tools.builtins,
        IdentityToolFamily::Shell => tools.shell,
        IdentityToolFamily::Comms => tools.comms,
        IdentityToolFamily::Memory => tools.memory,
        IdentityToolFamily::Workgraph => tools.workgraph,
        IdentityToolFamily::Mob => tools.mob,
        IdentityToolFamily::Schedule => tools.schedule,
        IdentityToolFamily::ImageGeneration => tools.image_generation,
    }
}

/// The names of every tool the build mounts for `family`, when its tools
/// may be added one by one; `None` for a family that has no such table.
/// The names are the running build's own, so a tool a later build adds to
/// the family is known here from that build on.
#[must_use]
pub fn identity_single_tool_names(family: IdentityToolFamily) -> Option<Vec<&'static str>> {
    SINGLE_TOOL_FAMILIES
        .iter()
        .find(|(listed, _)| *listed == family)
        .map(|(_, vocabularies)| {
            vocabularies
                .iter()
                .filter_map(|vocabulary| meerkat::tool_family_names(vocabulary))
                .flatten()
                .collect()
        })
}

/// The family of the tool named `tool`, when it is one an identity may add
/// by itself; `None` for any other name.
#[must_use]
pub fn identity_single_tool_family(tool: &str) -> Option<IdentityToolFamily> {
    SINGLE_TOOL_FAMILIES
        .iter()
        .map(|(family, _)| *family)
        .find(|family| {
            identity_single_tool_names(*family).is_some_and(|names| names.contains(&tool))
        })
}

impl IdentityToolOverrides {
    /// The overrides that switch each of `families` as given. A family
    /// given twice keeps its last switch.
    #[must_use]
    pub fn from_families(
        families: impl IntoIterator<Item = (IdentityToolFamily, IdentityToolSwitch)>,
    ) -> Self {
        Self {
            families: families.into_iter().collect(),
            tools: BTreeSet::new(),
        }
    }

    /// These overrides with `tools` as the single tools the identity adds,
    /// in place of the ones it added. A name given twice is held once.
    #[must_use]
    pub fn with_tools(mut self, tools: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.tools = tools.into_iter().map(Into::into).collect();
        self
    }

    /// Whether the identity follows its profile in everything: it
    /// overrides no family and adds no tool.
    #[must_use]
    pub fn is_inherit(&self) -> bool {
        self.families.is_empty() && self.tools.is_empty()
    }

    /// The single tools the identity adds to what its profile gives, by
    /// name, in ascending order.
    #[must_use]
    pub fn tools(&self) -> &BTreeSet<String> {
        &self.tools
    }

    /// The families the identity overrides, each with its switch, in the
    /// order of their names.
    // The member's own type (see it for why it is a map).
    #[allow(clippy::zero_sized_map_values)]
    #[must_use]
    pub fn families(&self) -> &BTreeMap<IdentityToolFamily, IdentityToolSwitch> {
        &self.families
    }

    /// The identity's override of `family`; `None` where it follows its
    /// profile.
    #[must_use]
    pub fn switch_of(&self, family: IdentityToolFamily) -> Option<IdentityToolSwitch> {
        self.families.get(&family).copied()
    }

    /// Refuse an override no identity's spec may hold: the comms family (a
    /// member is not built without it), and the mob family (it comes with
    /// spawn authority over the mob's profiles).
    pub fn validate(&self) -> Result<(), IdentityIntentError> {
        for (family, switch) in &self.families {
            match (family, switch) {
                (IdentityToolFamily::Comms, _) => {
                    return Err(IdentityIntentError::InvalidCreatedIdentity(
                        "the comms family is not switched per identity: no member is built \
                         without it"
                            .to_string(),
                    ));
                }
                (IdentityToolFamily::Mob, IdentityToolSwitch::Enable) => {
                    return Err(IdentityIntentError::InvalidCreatedIdentity(
                        "the mob family is not switched on per identity: it comes with spawn \
                         authority over the mob's profiles"
                            .to_string(),
                    ));
                }
                _ => {}
            }
        }
        for tool in &self.tools {
            if identity_single_tool_family(tool).is_none() {
                return Err(IdentityIntentError::InvalidCreatedIdentity(format!(
                    "the tool '{tool}' is not one an identity adds by itself: it is no tool of \
                     a family whose tools are added one by one"
                )));
            }
        }
        Ok(())
    }

    /// The tool configuration a build of the identity's member runs on,
    /// given `profile_tools`, the tool configuration of the profile that
    /// build resolves (its host's answer for the seat, or the role's
    /// current profile), and `definition`, the mob's current definition:
    /// each family the identity overrides switched on, every other family
    /// as the profile has it. A gated family switched on stays behind the
    /// configuration's own tool grant gate, so the build mounts it closed.
    /// The comms and the mob families are left as the profile has them.
    ///
    /// A single tool the identity adds reaches the build this way: where
    /// the configuration has the tool's family on (the profile gives it, or
    /// the identity enables it), nothing changes; where it has the family
    /// off, the family is switched on and every tool its switch can mount
    /// that the identity does not add joins the configuration's deny list,
    /// so the member sees and may call the added tools of that family and
    /// no other. Those names are the running build's own: every name of
    /// the vocabularies the built-in switch can mount
    /// ([`meerkat::BUILTINS_SWITCH_TOOL_FAMILIES`]), the tools that are
    /// added one by one ([`identity_single_tool_names`]) and the ones that
    /// come with the whole family only (the skill tools, the model switch
    /// tool).
    ///
    /// The definition bounds what the identity switches on: the enable of
    /// a family the definition does not offer is set aside, and that family
    /// is as the profile has it, as for an identity with no override. The
    /// shell, the image generation and the WorkGraph families are offered
    /// while a profile of the definition has them on, or is bound by
    /// reference to a realm profile; every other family is offered by every
    /// definition. The stored override is not changed: it is applied again
    /// once the definition offers the family.
    ///
    /// This is the rule every build of a store-owned identity's member
    /// applies to its row's overrides, so a read that answers what the next
    /// build mounts calls it and cannot differ from the build. It reads no
    /// lock: the role's deny list, read-only flag and tool grant gate are
    /// joined in by the build itself. An override the spec refuses
    /// ([`Self::validate`]) resolves as no override.
    ///
    /// A build under an inherited tool ceiling adds nothing from the row.
    /// With an explicit profile it keeps that profile's category switches;
    /// without one it opens categories for the ceiling. In neither case
    /// does a single-tool choice add denies for its siblings.
    #[must_use]
    pub fn resolve_tools(
        &self,
        profile_tools: &crate::profile::ToolConfig,
        definition: &crate::definition::MobDefinition,
    ) -> crate::profile::ToolConfig {
        let mut tools = self.as_offered_by(definition).switched(profile_tools);
        self.add_single_tools(&mut tools);
        tools
    }

    /// The names of the tools a build of the identity's member mounts by
    /// these overrides alone: the names mounted under
    /// [`Self::resolve_tools`] of `profile_tools` and `definition` that are
    /// not mounted under `profile_tools` itself. They are every tool of a
    /// family the overrides switch on where the profile has it off, and,
    /// where the overrides add single tools of a family the profile has
    /// off, exactly the added names. A tool the profile gives is never
    /// among them, and neither is one the profile's deny list names. The
    /// names are the running build's own vocabularies of each family.
    ///
    /// It is computed from the build's own rule, so what a build mounts and
    /// what a read answers cannot differ. Both are of a build without an
    /// inherited tool filter: a build under one takes nothing from the
    /// row, and the filter alone decides what its member sees.
    ///
    /// The names are those of the overrides as they are given here: a row
    /// changed after its member's last build is read as it stands, while
    /// the member keeps what it was built with until its next build. What
    /// is kept from a child the member spawns therefore does not read
    /// these names: see [`Self::tool_names_overrides_can_give_beyond`].
    #[must_use]
    pub fn tool_names_beyond_the_profile(
        &self,
        profile_tools: &crate::profile::ToolConfig,
        definition: &crate::definition::MobDefinition,
    ) -> BTreeSet<&'static str> {
        if self.is_inherit() {
            return BTreeSet::new();
        }
        let resolved = self.resolve_tools(profile_tools, definition);
        FAMILY_VOCABULARIES
            .iter()
            .filter(|(family, _)| {
                family_on(&resolved, *family) && !family_on(profile_tools, *family)
            })
            .flat_map(|(_, vocabularies)| vocabularies.iter())
            .filter_map(|vocabulary| meerkat::tool_family_switch_names(vocabulary))
            .flatten()
            .filter(|name| !resolved.deny.iter().any(|denied| denied == name))
            .collect()
    }

    /// The names of every tool an identity's overrides could give a build
    /// of its member beyond `profile_tools`, whatever its row holds: every
    /// name the switch of a family can mount, for each family
    /// `profile_tools` has off that an override can switch on or add single
    /// tools of. It holds [`Self::tool_names_beyond_the_profile`] of every
    /// overrides value under every definition: a superset of what a row
    /// gives in every state of the row.
    ///
    /// A member built beside a store-owned identity under a ceiling of the
    /// identity's own tools (a helper it spawns) is kept from these names,
    /// so its ceiling is what the identity's profile gives and does not
    /// depend on what the row names at the spawn. A row that handed a tool
    /// back while its member still runs on its earlier build therefore
    /// changes nothing for such a child: the tool was never within its
    /// ceiling. A store-owned member has tools of a family its profile has
    /// off by its row alone, so a child loses nothing the profile gives.
    #[must_use]
    pub fn tool_names_overrides_can_give_beyond(
        profile_tools: &crate::profile::ToolConfig,
    ) -> BTreeSet<&'static str> {
        FAMILY_VOCABULARIES
            .iter()
            .filter(|(family, _)| !family_on(profile_tools, *family))
            .flat_map(|(family, _)| family_switch_names(*family))
            .collect()
    }

    /// Mount the single tools these overrides add onto `tools`, a
    /// configuration their families are already applied to (see
    /// [`Self::resolve_tools`]). A name that is no tool of a family with a
    /// table adds nothing: the spec refuses it ([`Self::validate`]), and no
    /// value, validated or not, widens a build by it.
    fn add_single_tools(&self, tools: &mut crate::profile::ToolConfig) {
        for (family, _) in SINGLE_TOOL_FAMILIES {
            let Some(names) = identity_single_tool_names(*family) else {
                continue;
            };
            if !names.iter().any(|name| self.tools.contains(*name)) {
                continue;
            }
            let on = match family {
                IdentityToolFamily::Builtins => &mut tools.builtins,
                _ => continue,
            };
            if *on {
                continue;
            }
            *on = true;
            // Every name the switch can mount and the identity does not
            // add, not the addable names alone: the switch also brings
            // tools that are added with the whole family only.
            for name in family_switch_names(*family) {
                if !self.tools.contains(name) && !tools.deny.iter().any(|held| held == name) {
                    tools.deny.push(name.to_owned());
                }
            }
        }
    }

    /// `profile_tools` with each family these overrides name switched as
    /// they say, whatever a definition offers.
    fn switched(&self, profile_tools: &crate::profile::ToolConfig) -> crate::profile::ToolConfig {
        let mut tools = profile_tools.clone();
        crate::runtime::spec_compiler::apply_tool_category_overrides_to_tools(
            &mut tools,
            self.category_overrides(),
        );
        tools
    }

    /// These overrides as a build of a member of the mob of `definition`
    /// takes them: without the enable of a family the definition does not
    /// offer ([`IdentityToolFamily::offered_by`]). Such a family follows the
    /// profile, as it does for an identity with no override.
    fn as_offered_by(&self, definition: &crate::definition::MobDefinition) -> Self {
        Self {
            families: self
                .families
                .iter()
                .filter(|(family, _)| family.offered_by(definition))
                .map(|(family, switch)| (*family, *switch))
                .collect(),
            tools: self.tools.clone(),
        }
    }

    /// These overrides as the category overrides a build applies: each
    /// family named with its switch, every other one inheriting. What the
    /// spec refuses (the comms and the mob families) is left inheriting: no
    /// value, validated or not, widens a build by it.
    fn category_overrides(&self) -> meerkat_core::ToolCategoryOverrides {
        use meerkat_core::ToolCategoryOverride;
        let mut overrides = meerkat_core::ToolCategoryOverrides::default();
        for (family, switch) in &self.families {
            let category = match switch {
                IdentityToolSwitch::Enable => ToolCategoryOverride::Enable,
            };
            match family {
                IdentityToolFamily::Builtins => overrides.builtins = category,
                IdentityToolFamily::Shell => overrides.shell = category,
                IdentityToolFamily::Comms | IdentityToolFamily::Mob => {}
                IdentityToolFamily::Memory => overrides.memory = category,
                IdentityToolFamily::Workgraph => overrides.workgraph = category,
                IdentityToolFamily::Schedule => overrides.schedule = category,
                IdentityToolFamily::ImageGeneration => overrides.image_generation = category,
            }
        }
        overrides
    }
}

/// The declared spec of an identity: what a host's roster row declares for a
/// roster-owned identity, field for field, and what a store-owned identity's
/// row holds. Its profile is bound directly: the identity's tools, model and
/// skills come from that profile and the host's build at each build. A spec
/// can select a different model ([`Self::model_override`]) without changing
/// the profile's route, and add tools ([`Self::tool_overrides`]).
///
/// Its JSON is the roster row's: the same fields under the same names, each
/// one written (an absent value as `null`), so [`Self::spec_digest`] equals
/// the digest a host computes over its roster row of the same spec. The
/// optional keys are the exception. Following the profile, inheriting tools
/// and leaving the presentation group unset preserves the original keys,
/// bytes and digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CreatedIdentitySpec {
    pub identity: AgentIdentity,
    pub profile: ProfileName,
    #[serde(default)]
    pub addressability: IdentityAddressability,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub context: Option<serde_json::Value>,
    #[serde(default)]
    pub additional_instructions: Vec<String>,
    /// The identity's first turn: a kickoff is owed exactly when it is set
    /// (or when the profile runs autonomously, as for any fresh member).
    #[serde(default)]
    pub initial_message: Option<ContentInput>,
    #[serde(default)]
    pub runtime_mode_override: Option<crate::MobRuntimeMode>,
    #[serde(default)]
    pub backend: Option<crate::MobBackendKind>,
    #[serde(default)]
    pub binding: Option<meerkat_contracts::WireRuntimeBinding>,
    /// The bound member host the identity lives on, when it is placed.
    #[serde(default)]
    pub placement: Option<meerkat_contracts::WireHostRef>,
    /// Extra families or individual tools for this identity. A build without
    /// an inherited ceiling applies them to its resolved profile
    /// ([`IdentityToolOverrides::resolve_tools`]); the member's recorded
    /// profile does not include them. A spec with neither kind of extra
    /// omits the key and keeps its digest on older releases.
    #[serde(default, skip_serializing_if = "IdentityToolOverrides::is_inherit")]
    pub tool_overrides: IdentityToolOverrides,
    // Separate from every public, replaceable field. A release through
    // 0.9.23 rejects the unknown key rather than running the bare profile.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "explicit_model"
    )]
    model_override: Option<String>,
    /// The owner's presentation choice for the Console. Stored beside the
    /// identity, never added to the labels used by a policy or a selector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_group: Option<String>,
}

// The serde default handles absence. A present field must be an id, never
// null: otherwise the stored spec could read back as a different request.
fn explicit_model<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let model = String::deserialize(deserializer)?;
    validate_model_override(&model).map_err(serde::de::Error::custom)?;
    Ok(Some(model))
}

fn validate_model_override(model: &str) -> Result<(), IdentityIntentError> {
    validate_text("model_override", model)?;
    if model.chars().any(char::is_control) {
        return Err(IdentityIntentError::InvalidText {
            field: "model_override",
        });
    }
    Ok(())
}

impl CreatedIdentitySpec {
    /// The spec of `identity`, bound to `profile`, with nothing else set.
    #[must_use]
    pub fn new(identity: impl Into<AgentIdentity>, profile: impl Into<ProfileName>) -> Self {
        Self {
            identity: identity.into(),
            profile: profile.into(),
            addressability: IdentityAddressability::default(),
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: Vec::new(),
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
            tool_overrides: IdentityToolOverrides::default(),
            model_override: None,
            presentation_group: None,
        }
    }

    #[must_use]
    pub fn with_addressability(mut self, addressability: IdentityAddressability) -> Self {
        self.addressability = addressability;
        self
    }

    #[must_use]
    pub fn with_display_name(mut self, display_name: impl Into<String>) -> Self {
        self.display_name = Some(display_name.into());
        self
    }

    #[must_use]
    pub fn with_labels(mut self, labels: BTreeMap<String, String>) -> Self {
        self.labels = labels;
        self
    }

    #[must_use]
    pub fn with_context(mut self, context: serde_json::Value) -> Self {
        self.context = Some(context);
        self
    }

    #[must_use]
    pub fn with_additional_instructions(mut self, instructions: Vec<String>) -> Self {
        self.additional_instructions = instructions;
        self
    }

    #[must_use]
    pub fn with_initial_message(mut self, message: ContentInput) -> Self {
        self.initial_message = Some(message);
        self
    }

    #[must_use]
    pub fn with_runtime_mode_override(mut self, runtime_mode: crate::MobRuntimeMode) -> Self {
        self.runtime_mode_override = Some(runtime_mode);
        self
    }

    #[must_use]
    pub fn with_backend(mut self, backend: crate::MobBackendKind) -> Self {
        self.backend = Some(backend);
        self
    }

    #[must_use]
    pub fn with_binding(mut self, binding: meerkat_contracts::WireRuntimeBinding) -> Self {
        self.binding = Some(binding);
        self
    }

    #[must_use]
    pub fn with_placement(mut self, placement: meerkat_contracts::WireHostRef) -> Self {
        self.placement = Some(placement);
        self
    }

    /// The spec with `tool_overrides` as the families it switches,
    /// replacing what it held; the empty value follows the profile in
    /// everything.
    #[must_use]
    pub fn with_tool_overrides(mut self, tool_overrides: IdentityToolOverrides) -> Self {
        self.tool_overrides = tool_overrides;
        self
    }

    /// The model to use instead of following the declared profile's model.
    /// The provider, server and binding are still the profile's.
    #[must_use]
    pub fn model_override(&self) -> Option<&str> {
        self.model_override.as_deref()
    }

    /// Select a model for this identity alone. The host authorizes the
    /// choice before submitting a create or update, as it does the profile.
    #[must_use]
    pub fn with_model_override(mut self, model: impl Into<String>) -> Self {
        self.model_override = Some(model.into());
        self
    }

    /// Return to inheritance, for instance when changing roles.
    pub fn clear_model_override(&mut self) {
        self.model_override = None;
    }

    /// The spec's canonical digest: SHA-256 over its JSON with object keys
    /// sorted, as `sha256:<hex>`. A change's expected spec digest is checked
    /// against it, and it equals the digest of the roster row of the same
    /// spec.
    pub fn spec_digest(&self) -> Result<String, IdentityIntentError> {
        let value = serde_json::to_value(self)
            .map_err(|error| IdentityIntentError::Serialization(error.to_string()))?;
        canonical_json_digest(&value)
    }

    /// Refuse a spec whose identity or profile is not canonical text, whose
    /// display name is empty, or whose tool overrides hold a switch no
    /// identity may hold ([`IdentityToolOverrides::validate`]). A placed
    /// or externally bound identity ([`Self::is_hosted`]) holds no tool
    /// overrides at all: its member is not built from its row here, so an
    /// override would reach no build of it.
    pub fn validate(&self) -> Result<(), IdentityIntentError> {
        validate_identity(&self.identity)?;
        validate_text("profile", self.profile.as_str())?;
        if let Some(display_name) = &self.display_name {
            validate_text("display_name", display_name)?;
        }
        if let Some(group) = &self.presentation_group
            && (group.trim().is_empty() || group.chars().any(char::is_control))
        {
            return Err(IdentityIntentError::InvalidText {
                field: "presentation_group",
            });
        }
        for key in self.labels.keys() {
            validate_text("label_key", key)?;
        }
        if let Some(model) = self.model_override() {
            validate_model_override(model)?;
            if self.is_hosted() {
                return Err(IdentityIntentError::InvalidCreatedIdentity(
                    "a model override requires a local identity".to_owned(),
                ));
            }
        }
        self.tool_overrides.validate()?;
        if self.is_hosted() && !self.tool_overrides.is_inherit() {
            return Err(IdentityIntentError::InvalidCreatedIdentity(
                "tool overrides are not held for a placed or externally bound identity: its \
                 member is not built from its row here"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// Whether a member of this spec is placed or bound to a host or an
    /// external process: such an identity is hosted on its first use, never
    /// seated Dormant here.
    #[must_use]
    pub fn is_hosted(&self) -> bool {
        self.placement.is_some()
            || matches!(
                self.binding,
                Some(meerkat_contracts::WireRuntimeBinding::External { .. })
            )
    }
}

/// How an identity is prepared by its host before its first use: decided by
/// the host's policy for the identity's profile, whatever its custody.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IdentityPreparationMode {
    /// No preparation: the identity is seated at once.
    #[default]
    None,
    /// The host prepares its records and settles: until then the identity
    /// has no member, and deliveries to it are refused, retryable.
    Required,
    /// The host prepares a held, unpublished construction of the identity's
    /// member and settles by activating it: the identity is never seated
    /// Dormant.
    Constructed,
}

/// The presence a store-owned identity's row records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "presence", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum CreatedIdentityPresence {
    /// The identity is present: its member is seated, owed its seat, hosted
    /// on its first use or awaiting its held creation.
    Present,
    /// The identity's host preparation is pending: it has no member.
    /// `attempt` is its current construction attempt (0 before the first),
    /// and `constructed` says the preparation activates a held construction
    /// rather than seating it.
    PendingPreparation {
        attempt: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        constructed: bool,
    },
    /// The identity was removed: the row is its name's tombstone, and the
    /// name is never an identity or a member again.
    Removed,
    /// The identity is archived: it has no member, keeps its name and its
    /// record, and its unarchive seats it again on `archived_session`, the
    /// session its member was bound to.
    Archived {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archived_session: Option<SessionId>,
    },
}

/// Who asked for a change: recorded, never authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum IdentityChangeRequester {
    /// A member identity, attributed from its session, never from arguments.
    Agent { identity: AgentIdentity },
    /// The host, on one of its surfaces (the host plane, or `console`).
    Host { surface: String },
    /// An authenticated human principal.
    Human { principal: String },
}

impl IdentityChangeRequester {
    fn validate(&self) -> Result<(), IdentityIntentError> {
        match self {
            Self::Agent { identity } => validate_identity(identity),
            Self::Host { surface } => validate_text("requester_surface", surface),
            Self::Human { principal } => validate_text("requester_principal", principal),
        }
    }
}

/// The outcome of a change rule that commits a change without a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IdentityPolicyOutcome {
    Allow,
    Notify,
}

/// The consent a change committed under, sealed in the row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "form", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum IdentityChangeConsent {
    /// A durable decision's consent, from its execution permit
    /// ([`ConsentProvenance::Decided`]).
    Decided { provenance: ConsentProvenance },
    /// The change rule's outcome: the change needed no decision.
    Policy { outcome: IdentityPolicyOutcome },
    /// Consent decided outside Meerkat, accepted only on a host operator's
    /// import ([`ConsentProvenance::Imported`]).
    Imported { provenance: ConsentProvenance },
}

impl IdentityChangeConsent {
    fn validate(&self) -> Result<(), IdentityIntentError> {
        match self {
            Self::Decided {
                provenance: ConsentProvenance::Decided { .. },
            }
            | Self::Imported {
                provenance: ConsentProvenance::Imported { .. },
            }
            | Self::Policy { .. } => Ok(()),
            Self::Decided { .. } | Self::Imported { .. } => {
                Err(IdentityIntentError::InvalidCreatedIdentity(
                    "the consent's form and its provenance's kind differ".to_string(),
                ))
            }
        }
    }
}

/// Evidence a trusted host ingress attested about the source of a request:
/// recorded in provenance, never authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct IdentitySourceEvidence {
    /// The host adapter that attests it.
    pub attestor: String,
    /// What or whom the source is about.
    pub subject: String,
    /// The source event's reference.
    pub source_ref: String,
    /// When the source was observed, in UNIX milliseconds.
    pub observed_at_ms: u64,
}

impl IdentitySourceEvidence {
    #[must_use]
    pub fn new(
        attestor: impl Into<String>,
        subject: impl Into<String>,
        source_ref: impl Into<String>,
        observed_at_ms: u64,
    ) -> Self {
        Self {
            attestor: attestor.into(),
            subject: subject.into(),
            source_ref: source_ref.into(),
            observed_at_ms,
        }
    }
}

/// Where an adopted identity came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IdentityAdoptedFrom {
    /// A roster-owned identity.
    Roster,
    /// A worker member another member spawned.
    Worker,
}

/// How an identity's row entered the store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum IdentityEntered {
    /// A create committed it.
    Created,
    /// An adoption moved an existing member into store custody.
    Adopted {
        from: IdentityAdoptedFrom,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        former_spawner: Option<AgentIdentity>,
    },
    /// A host operator's import restored it.
    Imported,
    /// The removal of a roster-owned identity wrote it: the store's first
    /// row of the name, its tombstone.
    RosterRemoval,
}

/// How, when and at whose request an identity's row entered the store, and
/// under what consent. Written once, by the operation that wrote the row
/// first; recorded and shown. Whether an adoption from a roster spec wrote
/// the row is read for two decisions: by an import of the row, and for the
/// seat labels of the member such an adoption found
/// (`CreatedIdentityRecord::adopted_from_roster`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CreatedIdentityProvenance {
    pub entered: IdentityEntered,
    /// The id of the operation that wrote the row first.
    pub operation_id: String,
    /// When that operation committed, in UNIX milliseconds.
    pub at_ms: u64,
    pub requester: IdentityChangeRequester,
    /// Who drafted the request, when it was not the requester: recorded,
    /// never authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_evidence: Option<IdentitySourceEvidence>,
    pub consent: IdentityChangeConsent,
}

impl CreatedIdentityProvenance {
    /// The provenance of a create the host plane committed under an allow
    /// rule, as operation `operation_id` at `at_ms`.
    #[must_use]
    pub fn new(operation_id: impl Into<String>, at_ms: u64) -> Self {
        Self {
            entered: IdentityEntered::Created,
            operation_id: operation_id.into(),
            at_ms,
            requester: IdentityChangeRequester::Host {
                surface: "host".to_string(),
            },
            proposer: None,
            source_evidence: None,
            consent: IdentityChangeConsent::Policy {
                outcome: IdentityPolicyOutcome::Allow,
            },
        }
    }

    /// The provenance of an operation that wrote a row first.
    #[must_use]
    pub fn entered(
        entered: IdentityEntered,
        operation_id: impl Into<String>,
        at_ms: u64,
        requester: IdentityChangeRequester,
        consent: IdentityChangeConsent,
    ) -> Self {
        Self {
            entered,
            operation_id: operation_id.into(),
            at_ms,
            requester,
            proposer: None,
            source_evidence: None,
            consent,
        }
    }

    #[must_use]
    pub fn with_proposer(mut self, proposer: impl Into<String>) -> Self {
        self.proposer = Some(proposer.into());
        self
    }

    #[must_use]
    pub fn with_source_evidence(mut self, evidence: IdentitySourceEvidence) -> Self {
        self.source_evidence = Some(evidence);
        self
    }

    fn validate(&self) -> Result<(), IdentityIntentError> {
        validate_text("operation_id", &self.operation_id)?;
        self.requester.validate()?;
        self.consent.validate()
    }
}

/// An approved profile change of a store-owned identity whose restamp has not
/// committed yet: the role its member moves from. The row keeps it until the
/// restamp commits, so a restart before it carries the move out again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct PendingRoleMigration {
    pub from: ProfileName,
    // A role can move again before its first build. The seated predecessor
    // above need not be the one the kept session was actually built under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model_reset: Option<Box<SelectedModelReset>>,
}

/// A sealed choice was removed from this session's predecessor. The
/// enclosing update or successor seat supplies the identity and destination.
/// This is a build input, not a grant and not the old model id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SelectedModelReset {
    pub(crate) session_id: SessionId,
    pub(crate) from: ProfileName,
}

impl PendingRoleMigration {
    #[must_use]
    pub fn new(from: impl Into<ProfileName>) -> Self {
        Self {
            from: from.into(),
            model_reset: None,
        }
    }
}

/// How an owned edge entered its owner's record: the peer rule that admitted
/// it, or its owner's adoption into store custody (an adopted member's
/// current edge to another identity, which no peer rule admitted). It is
/// recorded, never authority: the host's policy reload re-applies its peer
/// rules to an adopted edge as to any owned edge, and ends it when they deny
/// it.
///
/// Its stored form is the rule's id as text, and `adopted` for an adoption:
/// the row's frozen shape, `{"peer": .., "rule": ".."}`. No peer rule takes
/// the id `adopted` ([`Self::rule`] refuses it).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum OwnedEdgeAdmission {
    /// The peer rule of this id admitted the edge.
    Rule(String),
    /// The edge was the owner's member's current edge when the owner was
    /// adopted into store custody.
    Adopted,
}

/// The stored token of an adopted edge's admission.
const ADOPTED_EDGE_TOKEN: &str = "adopted";

impl OwnedEdgeAdmission {
    /// The admission by the peer rule `id`: a valid text other than the
    /// adoption's reserved token.
    ///
    /// # Errors
    /// [`IdentityIntentError`] for an id that is not a valid text, or that
    /// is `adopted`.
    pub fn rule(id: impl Into<String>) -> Result<Self, IdentityIntentError> {
        let rule = Self::Rule(id.into());
        rule.validate()?;
        Ok(rule)
    }

    /// The admission's stored token: the rule's id, or `adopted`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Rule(id) => id,
            Self::Adopted => ADOPTED_EDGE_TOKEN,
        }
    }

    /// A peer rule's id is a valid text other than the adoption's token
    /// (which reads back as [`Self::Adopted`]).
    pub(crate) fn validate(&self) -> Result<(), IdentityIntentError> {
        match self {
            Self::Rule(id) => {
                validate_text("owned_edge_rule", id)?;
                if id == ADOPTED_EDGE_TOKEN {
                    return Err(IdentityIntentError::InvalidCreatedIdentity(format!(
                        "'{ADOPTED_EDGE_TOKEN}' is reserved for an adopted edge: no peer rule \
                         takes it"
                    )));
                }
                Ok(())
            }
            Self::Adopted => Ok(()),
        }
    }
}

impl Serialize for OwnedEdgeAdmission {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for OwnedEdgeAdmission {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let token = String::deserialize(deserializer)?;
        Ok(if token == ADOPTED_EDGE_TOKEN {
            Self::Adopted
        } else {
            Self::Rule(token)
        })
    }
}

/// An edge a change of this identity declared: the peer, an identity of
/// either custody, and how the edge entered (the peer rule that admitted
/// it, or the identity's adoption). The identity owns it: only its own
/// change, the host's policy reload that denies it, the removal of either
/// end and the mob's destroy end it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct OwnedIdentityEdge {
    pub peer: AgentIdentity,
    pub rule: OwnedEdgeAdmission,
}

impl OwnedIdentityEdge {
    #[must_use]
    pub fn new(peer: impl Into<AgentIdentity>, rule: OwnedEdgeAdmission) -> Self {
        Self {
            peer: peer.into(),
            rule,
        }
    }
}

/// The removal that tombstoned an identity: its operation, time, requester
/// and consent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct IdentityRemovalRecord {
    pub operation_id: String,
    pub at_ms: u64,
    pub requester: IdentityChangeRequester,
    pub consent: IdentityChangeConsent,
}

impl IdentityRemovalRecord {
    #[must_use]
    pub fn new(
        operation_id: impl Into<String>,
        at_ms: u64,
        requester: IdentityChangeRequester,
        consent: IdentityChangeConsent,
    ) -> Self {
        Self {
            operation_id: operation_id.into(),
            at_ms,
            requester,
            consent,
        }
    }

    fn validate(&self) -> Result<(), IdentityIntentError> {
        validate_text("removal_operation_id", &self.operation_id)?;
        self.requester.validate()?;
        self.consent.validate()
    }
}

/// A store-owned identity's desired record: its row in the identity store's
/// intents table (schema version 2), beside the host-adopted identity intents
/// (version 1). The identity's custody is the store; its spec, revision,
/// presence and provenance are sealed in its authority digest. A row this
/// build cannot read (another schema version, a field it does not know, a
/// broken seal) reads unreadable for its identity alone
/// ([`CreatedIdentityObservation::Unreadable`]).
///
/// The row holds: spec, revision, presence, a pending role migration,
/// owned edges, provenance, a removal record and whether its host holds its
/// creation (all since 0.9.9 to 0.9.11), and whether its seat is owed a
/// label restamp (0.9.15: an optional key, absent on every row that owes
/// none, so those rows and their digests are byte for byte what an earlier
/// release wrote; a row that carries it reads unreadable to an earlier
/// release, for its identity alone, until it is let go), and its spec's tool
/// overrides (an optional key of the spec, absent from every spec that
/// overrides no tool family, so those rows and their digests are byte for
/// byte what an earlier release wrote; a row whose spec carries it reads
/// unreadable to a release that does not know the member, for its identity
/// alone, until the overrides are reset). The same rule applies to the
/// optional `model_override` of a local spec: earlier readers refuse that
/// identity alone rather than build it with a different model. From 0.9.30
/// the same rule covers a same-role model update and an outstanding build
/// release. Unchanged rows keep their exact previous seal. Any other
/// change of its shape takes a new schema version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CreatedIdentityRecord {
    pub schema_version: u32,
    /// The mob the row belongs to, sealed with it.
    pub mob_id: MobId,
    pub agent_identity: AgentIdentity,
    /// The spec's revision, from 1; each committed update adds one.
    pub revision: u64,
    pub presence: CreatedIdentityPresence,
    /// The identity's declared spec. Absent only on the tombstone a
    /// roster-owned identity's removal wrote, and on a row written before
    /// the row carried its spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<CreatedIdentitySpec>,
    pub provenance: CreatedIdentityProvenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_role_migration: Option<PendingRoleMigration>,
    /// Whether the identity's seat is owed a label restamp: an update
    /// committed while its seated member's last seat row carried other
    /// labels than the updated row, and no seat row has carried the row's
    /// labels since. Only an update's commit sets it, in the update's own
    /// transaction; it is let go once a seat row carries the row's labels
    /// (a restamp, a respawn, a rotation, a seat), and by an archive or a
    /// removal, after which no seat is owed anything. While it is set a
    /// start seats the row's labels on the member's roster entry and a
    /// build of the member is compared with the row's labels. A row that
    /// owes none carries no such key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub label_restamp_owed: bool,
    /// A same-role edit put the spec in charge of the model on resume.
    /// This includes a return to the profile default. The spec supplies
    /// the model, never a previous build or the session it left behind.
    /// A profile move takes over under its own migration contract.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub model_updated: bool,
    /// A build may predate a committed change to this member's model or
    /// tools. Cleared on observing release, never on accepting the edit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub build_release_owed: bool,
    /// Only the registration observed when the edit committed can predate
    /// it. A same-session successor must never inherit its release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_release_registration: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owned_edges: Vec<OwnedIdentityEdge>,
    /// The removal that tombstoned the identity, once one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removal: Option<IdentityRemovalRecord>,
    /// Whether the identity's host holds its creation for its held protocol:
    /// no start seats it Dormant before its first creation, which its host's
    /// held spawn makes. A later life (after its member's retirement) is
    /// seated as any identity's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held_creation: bool,
    /// Digest of the complete store-sealed row, itself excluded.
    pub authority_digest: String,
}

impl CreatedIdentityRecord {
    /// A sealed record of `agent_identity`'s row in `mob_id`, with no spec.
    pub fn sealed(
        mob_id: MobId,
        agent_identity: AgentIdentity,
        revision: u64,
        presence: CreatedIdentityPresence,
        provenance: CreatedIdentityProvenance,
    ) -> Result<Self, IdentityIntentError> {
        Self {
            schema_version: CREATED_IDENTITY_SCHEMA_VERSION,
            mob_id,
            agent_identity,
            revision,
            presence,
            spec: None,
            provenance,
            pending_role_migration: None,
            label_restamp_owed: false,
            model_updated: false,
            build_release_owed: false,
            build_release_registration: None,
            owned_edges: Vec::new(),
            removal: None,
            held_creation: false,
            authority_digest: String::new(),
        }
        .resealed()
    }

    /// A sealed record of a store-owned identity's row for `spec`, at
    /// `revision`.
    pub fn with_spec(
        mob_id: MobId,
        spec: CreatedIdentitySpec,
        revision: u64,
        presence: CreatedIdentityPresence,
        provenance: CreatedIdentityProvenance,
    ) -> Result<Self, IdentityIntentError> {
        Self {
            schema_version: CREATED_IDENTITY_SCHEMA_VERSION,
            mob_id,
            agent_identity: spec.identity.clone(),
            revision,
            presence,
            spec: Some(spec),
            provenance,
            pending_role_migration: None,
            label_restamp_owed: false,
            model_updated: false,
            build_release_owed: false,
            build_release_registration: None,
            owned_edges: Vec::new(),
            removal: None,
            held_creation: false,
            authority_digest: String::new(),
        }
        .resealed()
    }

    /// The row with its pending role migration set (or cleared), sealed
    /// again.
    pub fn with_pending_role_migration(
        mut self,
        pending: Option<PendingRoleMigration>,
    ) -> Result<Self, IdentityIntentError> {
        self.pending_role_migration = pending;
        self.resealed()
    }

    /// The row with its owed label restamp recorded (or let go), sealed
    /// again.
    pub(crate) fn with_label_restamp_owed(
        mut self,
        owed: bool,
    ) -> Result<Self, IdentityIntentError> {
        self.label_restamp_owed = owed;
        self.resealed()
    }

    /// Whether an adoption from a roster spec wrote this row: its spec is
    /// what the identity's host declared for it, and the member the
    /// adoption found was seated before the identity had a row.
    pub(crate) fn adopted_from_roster(&self) -> bool {
        matches!(
            self.provenance.entered,
            IdentityEntered::Adopted {
                from: crate::identity::IdentityAdoptedFrom::Roster,
                ..
            }
        )
    }

    /// The row with its removal record set, sealed again.
    pub fn with_removal(
        mut self,
        removal: IdentityRemovalRecord,
    ) -> Result<Self, IdentityIntentError> {
        self.removal = Some(removal);
        self.resealed()
    }

    /// The row with its host's held creation recorded (or not), sealed
    /// again.
    pub fn with_held_creation(mut self, held_creation: bool) -> Result<Self, IdentityIntentError> {
        self.held_creation = held_creation;
        self.resealed()
    }

    /// The row with its owned edges set, in peer order, sealed again.
    ///
    /// # Errors
    /// [`IdentityIntentError`] for edges the row cannot hold: two to the
    /// same peer, an edge to the row's own identity or an invalid peer or
    /// rule, and any edge on a removed identity's row.
    pub fn with_owned_edges(
        mut self,
        mut edges: Vec<OwnedIdentityEdge>,
    ) -> Result<Self, IdentityIntentError> {
        edges.sort();
        edges.dedup();
        self.owned_edges = edges;
        self.resealed()
    }

    /// The row after an update: `spec` at the next revision, with the
    /// role migration and the label restamp the update leaves owed, sealed
    /// again.
    pub(crate) fn updated(
        mut self,
        spec: CreatedIdentitySpec,
        pending_role_migration: Option<PendingRoleMigration>,
        label_restamp_owed: bool,
    ) -> Result<Self, IdentityIntentError> {
        self.revision =
            self.revision
                .checked_add(1)
                .ok_or(IdentityIntentError::CounterExhausted {
                    counter: "created identity revision",
                })?;
        if let Some(before) = self.spec.as_ref() {
            let same_role = before.profile == spec.profile;
            let changed = before.model_override() != spec.model_override();
            self.model_updated = same_role && (self.model_updated || changed);
            if same_role && self.presence == CreatedIdentityPresence::Present {
                self.build_release_owed |= changed || before.tool_overrides != spec.tool_overrides;
            }
        }
        self.pending_role_migration = pending_role_migration;
        self.spec = Some(spec);
        self.label_restamp_owed = label_restamp_owed;
        self.resealed()
    }

    /// The row with `presence`, sealed again.
    pub(crate) fn with_presence(
        mut self,
        presence: CreatedIdentityPresence,
    ) -> Result<Self, IdentityIntentError> {
        if presence != CreatedIdentityPresence::Present {
            self.build_release_owed = false;
            self.build_release_registration = None;
        }
        self.presence = presence;
        self.resealed()
    }

    /// Seal the row's current content: compute its authority digest and
    /// validate it.
    pub(crate) fn resealed(mut self) -> Result<Self, IdentityIntentError> {
        self.authority_digest = String::new();
        self.authority_digest = self.canonical_authority_digest()?;
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), IdentityIntentError> {
        if self.schema_version != CREATED_IDENTITY_SCHEMA_VERSION {
            return Err(IdentityIntentError::UnsupportedSchemaVersion {
                record: "created_identity",
                version: self.schema_version,
            });
        }
        validate_text("mob_id", self.mob_id.as_str())?;
        validate_identity(&self.agent_identity)?;
        if self.revision == 0 {
            return Err(IdentityIntentError::ZeroIntentRevision);
        }
        self.provenance.validate()?;
        if let Some(spec) = &self.spec {
            spec.validate()?;
            if spec.identity != self.agent_identity {
                return Err(IdentityIntentError::InvalidCreatedIdentity(
                    "the row's spec names another identity than the row".to_string(),
                ));
            }
        }
        if let Some(removal) = &self.removal {
            removal.validate()?;
        }
        self.validate_owned_edges()?;
        match (&self.presence, &self.removal) {
            (CreatedIdentityPresence::Removed, _) | (_, None) => {}
            (_, Some(_)) => {
                return Err(IdentityIntentError::InvalidCreatedIdentity(
                    "only a removed identity's row records a removal".to_string(),
                ));
            }
        }
        if self.spec.is_none()
            && self.provenance.entered == IdentityEntered::RosterRemoval
            && self.presence != CreatedIdentityPresence::Removed
        {
            return Err(IdentityIntentError::InvalidCreatedIdentity(
                "a roster removal's row is a tombstone".to_string(),
            ));
        }
        if self.canonical_authority_digest()? != self.authority_digest {
            return Err(IdentityIntentError::DigestMismatch);
        }
        Ok(())
    }

    /// The digest of the row's spec, when the row carries one.
    pub fn spec_digest(&self) -> Result<Option<String>, IdentityIntentError> {
        self.spec
            .as_ref()
            .map(CreatedIdentitySpec::spec_digest)
            .transpose()
    }

    /// The row's owned edges hold one edge per peer, in peer order, none to
    /// the row's own identity, each with a valid peer and admission; a
    /// removed identity's row holds none (its removal ended them).
    fn validate_owned_edges(&self) -> Result<(), IdentityIntentError> {
        if self.presence == CreatedIdentityPresence::Removed && !self.owned_edges.is_empty() {
            return Err(IdentityIntentError::InvalidCreatedIdentity(
                "a removed identity's row owns no edge".to_string(),
            ));
        }
        let mut previous: Option<&AgentIdentity> = None;
        for edge in &self.owned_edges {
            validate_identity(&edge.peer)?;
            edge.rule.validate()?;
            if edge.peer == self.agent_identity {
                return Err(IdentityIntentError::InvalidCreatedIdentity(
                    "an identity owns no edge to itself".to_string(),
                ));
            }
            if previous.is_some_and(|previous| *previous >= edge.peer) {
                return Err(IdentityIntentError::InvalidCreatedIdentity(
                    "a row's owned edges name each peer once, in peer order".to_string(),
                ));
            }
            previous = Some(&edge.peer);
        }
        Ok(())
    }

    /// The digest of the row's sealed content: everything but the digest
    /// itself, under its own domain.
    pub fn canonical_authority_digest(&self) -> Result<String, IdentityIntentError> {
        #[derive(Serialize)]
        struct AuthorityMaterial<'a> {
            domain: &'static str,
            schema_version: u32,
            mob_id: &'a MobId,
            agent_identity: &'a AgentIdentity,
            revision: u64,
            presence: &'a CreatedIdentityPresence,
            #[serde(skip_serializing_if = "Option::is_none")]
            spec: Option<&'a CreatedIdentitySpec>,
            provenance: &'a CreatedIdentityProvenance,
            #[serde(skip_serializing_if = "Option::is_none")]
            pending_role_migration: Option<&'a PendingRoleMigration>,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            label_restamp_owed: bool,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            model_updated: bool,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            build_release_owed: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            build_release_registration: Option<uuid::Uuid>,
            #[serde(skip_serializing_if = "<[OwnedIdentityEdge]>::is_empty")]
            owned_edges: &'a [OwnedIdentityEdge],
            #[serde(skip_serializing_if = "Option::is_none")]
            removal: Option<&'a IdentityRemovalRecord>,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            held_creation: bool,
        }
        let bytes = serde_json::to_vec(&AuthorityMaterial {
            domain: "meerkat.identity.created_authority.v2",
            schema_version: self.schema_version,
            mob_id: &self.mob_id,
            agent_identity: &self.agent_identity,
            revision: self.revision,
            presence: &self.presence,
            spec: self.spec.as_ref(),
            provenance: &self.provenance,
            pending_role_migration: self.pending_role_migration.as_ref(),
            label_restamp_owed: self.label_restamp_owed,
            model_updated: self.model_updated,
            build_release_owed: self.build_release_owed,
            build_release_registration: self.build_release_registration,
            owned_edges: &self.owned_edges,
            removal: self.removal.as_ref(),
            held_creation: self.held_creation,
        })
        .map_err(|error| IdentityIntentError::Serialization(error.to_string()))?;
        Ok(sha256_digest(&bytes))
    }
}

/// How one row of the identity store's intents table reads to the created
/// identity scan.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CreatedIdentityObservation {
    /// A store-owned identity's row this build reads and validates.
    Created(CreatedIdentityRecord),
    /// A row of schema version 2 or later that this build cannot read: the
    /// identity reads unreadable, alone, and nothing acts on it.
    Unreadable {
        evidence_digest: String,
        detail: String,
    },
}

/// What a present store-owned row says of its member's seat labels: the
/// labels the row holds, whether it records that its seat is owed a label
/// restamp, and whether an adoption from a roster spec wrote it. A roster
/// entry reads the row's labels by these three
/// (`Roster::follow_identity_row_labels`), at a start and in a cold read
/// of the stored roster alike.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SeatLabelRow<'a> {
    pub(crate) labels: &'a BTreeMap<String, String>,
    pub(crate) label_restamp_owed: bool,
    pub(crate) adopted_from_roster: bool,
}

impl CreatedIdentityObservation {
    /// The row's word on its member's seat labels: of a row this build
    /// reads, whose identity is present and has a spec. `None` for every
    /// other row: no roster entry follows it.
    pub(crate) fn seat_label_row(&self) -> Option<SeatLabelRow<'_>> {
        match self {
            Self::Created(record) if record.presence == CreatedIdentityPresence::Present => {
                let spec = record.spec.as_ref()?;
                Some(SeatLabelRow {
                    labels: &spec.labels,
                    label_restamp_owed: record.label_restamp_owed,
                    adopted_from_roster: record.adopted_from_roster(),
                })
            }
            _ => None,
        }
    }
}

/// Classify one stored row of the identity store's intents table for the
/// created identity scan. `None` for a host-adopted intent's row (schema
/// version 1) and for a row whose schema version cannot be read: the intent
/// readers report those ([`super::IdentityStoredObservation`]).
#[must_use]
pub fn classify_created_identity_row(bytes: &[u8]) -> Option<CreatedIdentityObservation> {
    let version = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()?
        .get("schema_version")?
        .as_u64()?;
    if version < u64::from(CREATED_IDENTITY_SCHEMA_VERSION) {
        return None;
    }
    let unreadable = |detail: String| CreatedIdentityObservation::Unreadable {
        evidence_digest: sha256_digest(bytes),
        detail,
    };
    Some(
        match serde_json::from_slice::<CreatedIdentityRecord>(bytes) {
            Ok(record) => match record.validate() {
                Ok(()) => CreatedIdentityObservation::Created(record),
                Err(error) => unreadable(error.to_string()),
            },
            Err(error) => unreadable(format!(
                "created identity row (schema version {version}) does not match this build's \
                 schema: {error}"
            )),
        },
    )
}

/// The kind of an identity change ([`IdentityChangeReceipt::change`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IdentityChangeKind {
    Create,
    Update,
    Archive,
    Unarchive,
    Remove,
    /// A host's settle of an identity's pending preparation.
    SettlePreparation,
    /// A roster-owned identity's change: the partial declared apply of the
    /// identity its host's roster writer wrote.
    RosterApply,
    /// An existing member's adoption into store custody: a roster-owned
    /// identity, or a worker member.
    Adopt,
    /// The host operator's purge of the mob's rows of schema version 2 and
    /// later, before a downgrade, under the digest of their export.
    Purge,
    /// The host operator's import of an export after a roll-forward: each
    /// record re-created and its session re-bound.
    Import,
}

/// What a change did to one identity at its commit
/// ([`IdentityChangeReceiptEntry::outcome`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IdentityChangeEntryOutcome {
    /// The change committed; the identity is seated or owed its seat.
    Committed,
    /// The identity waits for its host's preparation.
    PendingPreparation,
    /// The identity is hosted on its first use.
    HostedOnFirstUse,
    /// The identity awaits its held creation.
    AwaitingHeldCreation,
    /// The identity's member retires; its removal ends at the retirement's
    /// end.
    Retiring,
    /// The identity was removed: its name is tombstoned.
    Removed,
    /// The identity's member retires; its archive ends at the retirement's
    /// end.
    Archiving,
    /// The identity is archived.
    Archived,
    /// The identity is listed again, or unarchived.
    Restored,
    /// The activation of the identity's held construction was accepted: its
    /// publication seats it, and one that ends otherwise leaves it pending.
    Activating,
    /// A purge removed the identity's row.
    Purged,
    /// An import found the identity's row already restored: nothing
    /// changed.
    Unchanged,
    /// An import left the name as its current holder has it (a roster, a
    /// member, or another row of the name): its record was not restored.
    NameTakenMeanwhile,
}

/// One identity of a change's receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct IdentityChangeReceiptEntry {
    pub identity: AgentIdentity,
    /// The identity's spec digest after the change, when the store holds
    /// its spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_digest: Option<String>,
    /// The identity's spec revision after the change, for a store-owned
    /// identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    pub outcome: IdentityChangeEntryOutcome,
    /// An adoption's edges that became the identity's owned edges: its
    /// member's current edges to other identities.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owned_edges: Vec<AgentIdentity>,
    /// An adoption's edges that stayed plain wiring: its member's current
    /// edges to members that are no identity (owned edges join identities
    /// only), and those another identity owns.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plain_edges: Vec<AgentIdentity>,
}

impl IdentityChangeReceiptEntry {
    #[must_use]
    pub fn new(identity: AgentIdentity, outcome: IdentityChangeEntryOutcome) -> Self {
        Self {
            identity,
            spec_digest: None,
            revision: None,
            outcome,
            owned_edges: Vec::new(),
            plain_edges: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_spec(mut self, spec_digest: String, revision: Option<u64>) -> Self {
        self.spec_digest = Some(spec_digest);
        self.revision = revision;
        self
    }

    /// An adoption's edges: those that became owned, and those that stayed
    /// plain wiring.
    #[must_use]
    pub fn with_adopted_edges(
        mut self,
        owned_edges: Vec<AgentIdentity>,
        plain_edges: Vec<AgentIdentity>,
    ) -> Self {
        self.owned_edges = owned_edges;
        self.plain_edges = plain_edges;
        self
    }
}

/// The receipt of one identity change: one per operation, keyed by its id in
/// its mob, inserted once, in the same store transaction as the change. A
/// retry with the same id and request digest replays it. A retry under a
/// decision permit must also match the sealed consent. It records who asked
/// and the consent the change committed under, for every change (an
/// identity's row keeps only the provenance of the operation that wrote it
/// first, and its removal's).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct IdentityChangeReceipt {
    pub schema_version: u32,
    pub mob_id: MobId,
    pub operation_id: String,
    pub request_digest: String,
    pub change: IdentityChangeKind,
    /// Who asked for the change: recorded, never authority.
    pub requester: IdentityChangeRequester,
    /// The consent the change committed under.
    pub consent: IdentityChangeConsent,
    pub identities: Vec<IdentityChangeReceiptEntry>,
    /// When the change committed, in UNIX milliseconds.
    pub committed_at_ms: u64,
    /// Digest of the complete receipt, itself excluded.
    pub authority_digest: String,
}

impl IdentityChangeReceipt {
    /// Whether this receipt sealed the exact consent of a decision's
    /// permit. A policy or import can carry the same request digest.
    #[must_use]
    pub fn matches_decided_consent(&self, expected: &ConsentProvenance) -> bool {
        matches!(&self.consent, IdentityChangeConsent::Decided { provenance }
            if provenance == expected)
    }

    /// A sealed receipt of a change the host plane committed under an allow
    /// rule ([`Self::with_attribution`] records another requester and
    /// consent).
    pub fn sealed(
        mob_id: MobId,
        operation_id: impl Into<String>,
        request_digest: impl Into<String>,
        change: IdentityChangeKind,
        identities: Vec<IdentityChangeReceiptEntry>,
        committed_at_ms: u64,
    ) -> Result<Self, IdentityIntentError> {
        Self {
            schema_version: IDENTITY_CHANGE_RECEIPT_SCHEMA_VERSION,
            mob_id,
            operation_id: operation_id.into(),
            request_digest: request_digest.into(),
            change,
            requester: IdentityChangeRequester::Host {
                surface: "host".to_string(),
            },
            consent: IdentityChangeConsent::Policy {
                outcome: IdentityPolicyOutcome::Allow,
            },
            identities,
            committed_at_ms,
            authority_digest: String::new(),
        }
        .resealed()
    }

    /// The receipt with its requester and consent, sealed again.
    pub fn with_attribution(
        mut self,
        requester: IdentityChangeRequester,
        consent: IdentityChangeConsent,
    ) -> Result<Self, IdentityIntentError> {
        self.requester = requester;
        self.consent = consent;
        self.resealed()
    }

    fn resealed(mut self) -> Result<Self, IdentityIntentError> {
        self.authority_digest = String::new();
        self.authority_digest = self.canonical_authority_digest()?;
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), IdentityIntentError> {
        if self.schema_version != IDENTITY_CHANGE_RECEIPT_SCHEMA_VERSION {
            return Err(IdentityIntentError::UnsupportedSchemaVersion {
                record: "identity_change_receipt",
                version: self.schema_version,
            });
        }
        validate_text("mob_id", self.mob_id.as_str())?;
        validate_text("operation_id", &self.operation_id)?;
        validate_text("request_digest", &self.request_digest)?;
        self.requester.validate()?;
        self.consent.validate()?;
        if self.identities.is_empty() || self.identities.len() > IDENTITY_CHANGE_BATCH_MAX {
            return Err(IdentityIntentError::InvalidOperationReceipt);
        }
        for entry in &self.identities {
            validate_identity(&entry.identity)?;
        }
        if self.canonical_authority_digest()? != self.authority_digest {
            return Err(IdentityIntentError::DigestMismatch);
        }
        Ok(())
    }

    /// The identity whose name keys the receipt in a store that keys
    /// receipts by one identity: the change's first.
    #[must_use]
    pub fn key_identity(&self) -> &AgentIdentity {
        &self.identities[0].identity
    }

    pub fn canonical_authority_digest(&self) -> Result<String, IdentityIntentError> {
        #[derive(Serialize)]
        struct AuthorityMaterial<'a> {
            domain: &'static str,
            schema_version: u32,
            mob_id: &'a MobId,
            operation_id: &'a str,
            request_digest: &'a str,
            change: IdentityChangeKind,
            requester: &'a IdentityChangeRequester,
            consent: &'a IdentityChangeConsent,
            identities: &'a [IdentityChangeReceiptEntry],
            committed_at_ms: u64,
        }
        let bytes = serde_json::to_vec(&AuthorityMaterial {
            domain: "meerkat.identity.change_receipt.v1",
            schema_version: self.schema_version,
            mob_id: &self.mob_id,
            operation_id: &self.operation_id,
            request_digest: &self.request_digest,
            change: self.change,
            requester: &self.requester,
            consent: &self.consent,
            identities: &self.identities,
            committed_at_ms: self.committed_at_ms,
        })
        .map_err(|error| IdentityIntentError::Serialization(error.to_string()))?;
        Ok(sha256_digest(&bytes))
    }
}

/// A retry's answer from a receipt store
/// ([`IdentityChangeReceiptObservation`]): no receipt, the same operation
/// with the same digest, or the same id under another digest.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum IdentityChangeReceiptObservation {
    Absent,
    Same(IdentityChangeReceipt),
    Other(IdentityChangeReceipt),
}

impl IdentityChangeReceiptObservation {
    /// How `stored` (the receipt under an operation's id, if any) answers a
    /// request of `request_digest`.
    #[must_use]
    pub fn of(stored: Option<IdentityChangeReceipt>, request_digest: &str) -> Self {
        match stored {
            None => Self::Absent,
            Some(receipt) if receipt.request_digest == request_digest => Self::Same(receipt),
            Some(receipt) => Self::Other(receipt),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A spec with every field set but the backend and the binding.
    fn alpha_spec() -> CreatedIdentitySpec {
        CreatedIdentitySpec::new("alpha", "worker")
            .with_addressability(IdentityAddressability::InternalOnly)
            .with_display_name("Alpha")
            .with_labels(BTreeMap::from([("team".to_string(), "blue".to_string())]))
            .with_context(serde_json::json!({"desk": "north"}))
            .with_additional_instructions(vec!["Be brief.".to_string()])
            .with_initial_message(ContentInput::from("Hello."))
            .with_runtime_mode_override(crate::MobRuntimeMode::TurnDriven)
            .with_placement(meerkat_contracts::WireHostRef("host-peer".to_string()))
    }

    /// A present store-owned row with every optional part set.
    fn alpha_row() -> CreatedIdentityRecord {
        let provenance = CreatedIdentityProvenance::entered(
            IdentityEntered::Created,
            "create-alpha",
            1_700_000_000_000,
            IdentityChangeRequester::Agent {
                identity: AgentIdentity::from("lead"),
            },
            IdentityChangeConsent::Policy {
                outcome: IdentityPolicyOutcome::Notify,
            },
        )
        .with_proposer("drafting-session")
        .with_source_evidence(IdentitySourceEvidence::new(
            "host-adapter",
            "ticket-7",
            "event-9",
            1_699_999_999_000,
        ));
        CreatedIdentityRecord::with_spec(
            MobId::from("mob"),
            alpha_spec(),
            3,
            CreatedIdentityPresence::Present,
            provenance,
        )
        .and_then(|row| row.with_pending_role_migration(Some(PendingRoleMigration::new("analyst"))))
        .and_then(|row| {
            row.with_owned_edges(vec![OwnedIdentityEdge::new(
                "beta",
                OwnedEdgeAdmission::rule("team-peers")?,
            )])
        })
        .expect("a sealed row")
    }

    /// The tombstone a roster-owned identity's removal writes: the store's
    /// first row of the name, with no spec.
    fn gamma_tombstone() -> CreatedIdentityRecord {
        let requester = IdentityChangeRequester::Host {
            surface: "console".to_string(),
        };
        let consent = IdentityChangeConsent::Policy {
            outcome: IdentityPolicyOutcome::Allow,
        };
        CreatedIdentityRecord::sealed(
            MobId::from("mob"),
            AgentIdentity::from("gamma"),
            1,
            CreatedIdentityPresence::Removed,
            CreatedIdentityProvenance::entered(
                IdentityEntered::RosterRemoval,
                "remove-gamma",
                5,
                requester.clone(),
                consent.clone(),
            ),
        )
        .and_then(|row| {
            row.with_removal(IdentityRemovalRecord::new(
                "remove-gamma",
                5,
                requester,
                consent,
            ))
        })
        .expect("a sealed tombstone")
    }

    /// The row's stored form is pinned: its fields, their names and forms,
    /// and the authority digest over them. The first release that writes
    /// rows of schema version 2 freezes this shape; a later change takes a
    /// new schema version.
    #[test]
    fn the_v2_row_schema_is_pinned() {
        let row = alpha_row();
        assert_eq!(
            serde_json::to_value(&row).expect("encode the row"),
            serde_json::json!({
                "schema_version": 2,
                "mob_id": "mob",
                "agent_identity": "alpha",
                "revision": 3,
                "presence": {"presence": "present"},
                "spec": {
                    "identity": "alpha",
                    "profile": "worker",
                    "addressability": "internal_only",
                    "display_name": "Alpha",
                    "labels": {"team": "blue"},
                    "context": {"desk": "north"},
                    "additional_instructions": ["Be brief."],
                    "initial_message": "Hello.",
                    "runtime_mode_override": "turn_driven",
                    "backend": null,
                    "binding": null,
                    "placement": "host-peer"
                },
                "provenance": {
                    "entered": {"kind": "created"},
                    "operation_id": "create-alpha",
                    "at_ms": 1_700_000_000_000_u64,
                    "requester": {"kind": "agent", "identity": "lead"},
                    "proposer": "drafting-session",
                    "source_evidence": {
                        "attestor": "host-adapter",
                        "subject": "ticket-7",
                        "source_ref": "event-9",
                        "observed_at_ms": 1_699_999_999_000_u64
                    },
                    "consent": {"form": "policy", "outcome": "notify"}
                },
                "pending_role_migration": {"from": "analyst"},
                "owned_edges": [{"peer": "beta", "rule": "team-peers"}],
                "authority_digest":
                    "sha256:0c67b480ecd87a386407d5d02ea364d0e2cf96e0da127b3374032ed5ec1204c9"
            })
        );
        assert_eq!(
            row.spec_digest().expect("the spec digest"),
            Some(
                "sha256:2027f0834a536aa6d978ec3cee0bde3cf254937c0f69ce30b89673ce85b64479"
                    .to_string()
            ),
            "the spec digest is the canonical digest of the roster row of the same spec"
        );

        let tombstone = gamma_tombstone();
        assert_eq!(
            serde_json::to_value(&tombstone).expect("encode the tombstone"),
            serde_json::json!({
                "schema_version": 2,
                "mob_id": "mob",
                "agent_identity": "gamma",
                "revision": 1,
                "presence": {"presence": "removed"},
                "provenance": {
                    "entered": {"kind": "roster_removal"},
                    "operation_id": "remove-gamma",
                    "at_ms": 5,
                    "requester": {"kind": "host", "surface": "console"},
                    "consent": {"form": "policy", "outcome": "allow"}
                },
                "removal": {
                    "operation_id": "remove-gamma",
                    "at_ms": 5,
                    "requester": {"kind": "host", "surface": "console"},
                    "consent": {"form": "policy", "outcome": "allow"}
                },
                "authority_digest":
                    "sha256:61295b263e58b28231f97de905d1b7da929ce3f0f415edf4b11d1292229703e5"
            })
        );

        // A row whose host holds its creation records it, and its seal
        // covers it.
        let held = alpha_row()
            .with_held_creation(true)
            .expect("a sealed held row");
        let held_value = serde_json::to_value(&held).expect("encode the held row");
        assert_eq!(held_value["held_creation"], serde_json::json!(true));
        assert_ne!(
            held.authority_digest,
            alpha_row().authority_digest,
            "the seal covers the held creation"
        );

        // The two other presences' forms.
        let session =
            SessionId::parse("00000000-0000-4000-8000-000000000001").expect("a session id");
        assert_eq!(
            serde_json::to_value(CreatedIdentityPresence::Archived {
                archived_session: Some(session),
            })
            .expect("encode the presence"),
            serde_json::json!({
                "presence": "archived",
                "archived_session": "00000000-0000-4000-8000-000000000001"
            })
        );
        assert_eq!(
            serde_json::to_value(CreatedIdentityPresence::PendingPreparation {
                attempt: 2,
                constructed: true,
            })
            .expect("encode the presence"),
            serde_json::json!({"presence": "pending_preparation", "attempt": 2, "constructed": true})
        );
    }

    /// A row with a field this build does not know, or whose seal does not
    /// match its content, reads unreadable for its identity alone; a row of
    /// this build's shape reads back as written.
    #[test]
    fn a_v2_row_this_build_cannot_read_is_unreadable() {
        let row = alpha_row();
        let bytes = serde_json::to_vec(&row).expect("encode the row");
        assert_eq!(
            classify_created_identity_row(&bytes),
            Some(CreatedIdentityObservation::Created(row.clone()))
        );

        let mut later = serde_json::to_value(&row).expect("encode the row");
        later["spec"]["a_later_field"] = serde_json::json!(true);
        assert!(matches!(
            classify_created_identity_row(&serde_json::to_vec(&later).expect("encode")),
            Some(CreatedIdentityObservation::Unreadable { .. })
        ));

        let mut forged = serde_json::to_value(&row).expect("encode the row");
        forged["spec"]["profile"] = serde_json::json!("admin");
        assert!(matches!(
            classify_created_identity_row(&serde_json::to_vec(&forged).expect("encode")),
            Some(CreatedIdentityObservation::Unreadable { .. })
        ));
    }

    /// A row's owed label restamp is one optional key. A row that owes none
    /// carries no such key and keeps its digest, byte for byte what a
    /// release without the key wrote and reads. A row that owes one
    /// carries the key under another digest, reads back as written, and
    /// lets it go to the bytes and digest it had before.
    #[test]
    fn a_created_identity_row_carries_an_owed_label_restamp_only_while_one_is_owed() {
        let row = alpha_row();
        let stored = serde_json::to_vec(&row).expect("encode");
        assert!(!row.label_restamp_owed);
        assert!(
            serde_json::to_value(&row)
                .expect("encode")
                .get("label_restamp_owed")
                .is_none(),
            "a row that owes no restamp carries no key"
        );
        let cleared = row
            .clone()
            .with_label_restamp_owed(false)
            .expect("a sealed row");
        assert_eq!(cleared.authority_digest, row.authority_digest);
        assert_eq!(serde_json::to_vec(&cleared).expect("encode"), stored);

        let owed = row
            .clone()
            .with_label_restamp_owed(true)
            .expect("a sealed row");
        assert_ne!(owed.authority_digest, row.authority_digest);
        let owed_stored = serde_json::to_vec(&owed).expect("encode");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&owed_stored)
                .expect("decode")
                .get("label_restamp_owed"),
            Some(&serde_json::Value::Bool(true))
        );
        assert_eq!(
            classify_created_identity_row(&owed_stored),
            Some(CreatedIdentityObservation::Created(owed.clone())),
            "the row reads back as written"
        );
        let settled = owed.with_label_restamp_owed(false).expect("a sealed row");
        assert_eq!(serde_json::to_vec(&settled).expect("encode"), stored);

        // An update writes what it is told is owed, at the next revision.
        let updated = row
            .clone()
            .updated(alpha_spec(), None, true)
            .expect("the updated row");
        assert!(updated.label_restamp_owed);
        assert_eq!(updated.revision, row.revision + 1);
    }

    /// A receipt is replayed only under the same request digest.
    #[test]
    fn a_receipt_answers_the_same_digest_replayed_and_another_reused() {
        let receipt = IdentityChangeReceipt::sealed(
            MobId::from("mob"),
            "create-alpha",
            "sha256:request",
            IdentityChangeKind::Create,
            vec![IdentityChangeReceiptEntry::new(
                AgentIdentity::from("alpha"),
                IdentityChangeEntryOutcome::Committed,
            )],
            9,
        )
        .expect("a sealed receipt");
        assert_eq!(
            IdentityChangeReceiptObservation::of(Some(receipt.clone()), "sha256:request"),
            IdentityChangeReceiptObservation::Same(receipt.clone())
        );
        assert_eq!(
            IdentityChangeReceiptObservation::of(Some(receipt.clone()), "sha256:other"),
            IdentityChangeReceiptObservation::Other(receipt)
        );
        assert_eq!(
            IdentityChangeReceiptObservation::of(None, "sha256:request"),
            IdentityChangeReceiptObservation::Absent
        );
    }

    /// An owned edge's admission is a closed, typed value: a peer rule's id,
    /// or the adoption, whose token `adopted` no rule takes. Its stored form
    /// is the row's frozen `rule` text.
    #[test]
    fn an_owned_edge_admission_is_a_rule_or_the_adoption() {
        assert!(OwnedEdgeAdmission::rule("adopted").is_err());
        assert!(OwnedEdgeAdmission::rule("").is_err());
        let rule = OwnedEdgeAdmission::rule("team-peers").expect("a rule id");
        for (admission, token) in [
            (rule, "team-peers"),
            (OwnedEdgeAdmission::Adopted, "adopted"),
        ] {
            let edge = OwnedIdentityEdge::new("beta", admission.clone());
            let encoded = serde_json::to_value(&edge).expect("encode the edge");
            assert_eq!(encoded, serde_json::json!({"peer": "beta", "rule": token}));
            let decoded: OwnedIdentityEdge =
                serde_json::from_value(encoded).expect("decode the edge");
            assert_eq!(decoded.rule, admission);
        }
    }

    /// A row's owned edges name each peer once and never the row's own
    /// identity, and a removed identity's row owns none: a row that breaks
    /// any of them is refused.
    #[test]
    fn a_row_owns_one_edge_per_peer_and_none_once_removed() {
        let rule = || OwnedEdgeAdmission::rule("team-peers").expect("a rule id");
        assert!(
            alpha_row()
                .with_owned_edges(vec![OwnedIdentityEdge::new("alpha", rule())])
                .is_err(),
            "no edge to itself"
        );
        assert!(
            alpha_row()
                .with_owned_edges(vec![
                    OwnedIdentityEdge::new("beta", rule()),
                    OwnedIdentityEdge::new("beta", OwnedEdgeAdmission::Adopted),
                ])
                .is_err(),
            "one edge per peer"
        );
        assert!(
            alpha_row()
                .with_owned_edges(vec![OwnedIdentityEdge::new(
                    "beta",
                    OwnedEdgeAdmission::Rule("adopted".to_owned()),
                )])
                .is_err(),
            "no peer rule takes the adoption's token"
        );
        let edges = alpha_row()
            .with_owned_edges(vec![
                OwnedIdentityEdge::new("gamma", rule()),
                OwnedIdentityEdge::new("beta", rule()),
            ])
            .expect("edges to two peers");
        assert_eq!(
            edges
                .owned_edges
                .iter()
                .map(|edge| edge.peer.as_str())
                .collect::<Vec<_>>(),
            ["beta", "gamma"],
            "kept in peer order"
        );
        assert!(
            edges
                .with_presence(CreatedIdentityPresence::Removed)
                .is_err(),
            "a removed identity's row owns no edge"
        );
    }

    /// The stored form of a spec bound to `worker` with nothing else set,
    /// as every release since the row carried its spec writes it: twelve
    /// keys, an absent value as `null`.
    fn beta_spec_json() -> serde_json::Value {
        serde_json::json!({
            "identity": "beta",
            "profile": "worker",
            "addressability": "addressable",
            "display_name": null,
            "labels": {},
            "context": null,
            "additional_instructions": [],
            "initial_message": null,
            "runtime_mode_override": null,
            "backend": null,
            "binding": null,
            "placement": null
        })
    }

    /// [`beta_spec_json`] with the spec's tool overrides member: two
    /// families switched on.
    fn beta_spec_json_with_tool_overrides() -> serde_json::Value {
        let mut stored = beta_spec_json();
        stored["tool_overrides"] =
            serde_json::json!({"families": {"memory": "enable", "shell": "enable"}});
        stored
    }

    /// The spec as releases 0.9.18 and 0.9.19 read it (`CreatedIdentitySpec`
    /// at the tags v0.9.18 and v0.9.19, which have the same twelve members,
    /// field for field, refusing a key they do not know). A frozen copy of
    /// the type, not the released binary. A row whose spec those releases
    /// cannot read is unreadable there for its identity alone: the member
    /// is not built, and its name stays held.
    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct SpecAsRelease0918Reads {
        identity: String,
        profile: String,
        #[serde(default)]
        addressability: serde_json::Value,
        #[serde(default)]
        display_name: serde_json::Value,
        #[serde(default)]
        labels: serde_json::Value,
        #[serde(default)]
        context: serde_json::Value,
        #[serde(default)]
        additional_instructions: serde_json::Value,
        #[serde(default)]
        initial_message: serde_json::Value,
        #[serde(default)]
        runtime_mode_override: serde_json::Value,
        #[serde(default)]
        backend: serde_json::Value,
        #[serde(default)]
        binding: serde_json::Value,
        #[serde(default)]
        placement: serde_json::Value,
    }

    /// A spec that overrides no tool family is written exactly as before:
    /// the same twelve keys and the same digests, so every row an earlier
    /// release wrote reads as written and keeps its seal.
    #[test]
    fn a_spec_that_overrides_no_tool_family_keeps_its_bytes_and_digests() {
        let beta = CreatedIdentitySpec::new("beta", "worker");
        assert_eq!(
            serde_json::to_value(&beta).expect("encode the spec"),
            beta_spec_json()
        );
        assert_eq!(
            beta.spec_digest().expect("the spec digest"),
            "sha256:33dbfe45ac69c4ed951be88d699e700c431c9b24bcde5a8a28c1031b6b9f76e6"
        );
        assert_eq!(
            serde_json::from_value::<CreatedIdentitySpec>(beta_spec_json())
                .expect("the stored spec reads"),
            beta
        );
        assert_eq!(
            alpha_spec().spec_digest().expect("the spec digest"),
            "sha256:2027f0834a536aa6d978ec3cee0bde3cf254937c0f69ce30b89673ce85b64479"
        );
        assert_eq!(
            alpha_row().authority_digest,
            "sha256:0c67b480ecd87a386407d5d02ea364d0e2cf96e0da127b3374032ed5ec1204c9"
        );
    }

    #[test]
    fn presentation_group_is_saved_separately_from_labels_and_covered_by_the_digest() {
        let original = alpha_spec();
        let mut chosen = original.clone();
        chosen.presentation_group = Some("Editorial".to_string());
        chosen.validate().unwrap();
        assert_ne!(
            chosen.spec_digest().unwrap(),
            original.spec_digest().unwrap()
        );
        let bytes = serde_json::to_vec(&chosen).unwrap();
        let mut saved: CreatedIdentitySpec = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved, chosen);
        assert_eq!(saved.labels, original.labels);
        saved.presentation_group = None;
        assert_eq!(saved, original);
        for invalid in ["", "  ", "a\nb"] {
            saved.presentation_group = Some(invalid.to_string());
            assert!(saved.validate().is_err());
        }
    }

    /// The v0.9.23 reader's exact fields and defaults. This frozen type
    /// guards the downgrade behavior without running a previous binary.
    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct SpecAsRelease0923Reads {
        identity: AgentIdentity,
        profile: ProfileName,
        #[serde(default)]
        addressability: IdentityAddressability,
        #[serde(default)]
        display_name: Option<String>,
        #[serde(default)]
        labels: BTreeMap<String, String>,
        #[serde(default)]
        context: Option<serde_json::Value>,
        #[serde(default)]
        additional_instructions: Vec<String>,
        #[serde(default)]
        initial_message: Option<ContentInput>,
        #[serde(default)]
        runtime_mode_override: Option<crate::MobRuntimeMode>,
        #[serde(default)]
        backend: Option<crate::MobBackendKind>,
        #[serde(default)]
        binding: Option<meerkat_contracts::WireRuntimeBinding>,
        #[serde(default)]
        placement: Option<meerkat_contracts::WireHostRef>,
        #[serde(default)]
        tool_overrides: IdentityToolOverrides,
    }

    #[test]
    fn selected_model_edit_seals_the_release_and_resume_rule_even_after_a_reset() {
        let spec = CreatedIdentitySpec::new("alpha", "worker");
        let initial = CreatedIdentityRecord::with_spec(
            MobId::from("mob"),
            spec.clone(),
            1,
            CreatedIdentityPresence::Present,
            alpha_row().provenance,
        )
        .unwrap();
        let plain = serde_json::to_value(&initial).unwrap();
        for field in ["model_updated", "build_release_owed"] {
            assert!(plain.get(field).is_none());
        }
        let edited = initial
            .updated(spec.clone().with_model_override("gpt-5.5"), None, false)
            .unwrap();
        let reset = edited.updated(spec, None, false).unwrap();
        let stored = serde_json::to_value(&reset).unwrap();
        for field in ["model_updated", "build_release_owed"] {
            assert_eq!(stored[field], true);
            let mut damaged = stored.clone();
            damaged.as_object_mut().unwrap().remove(field);
            let row: CreatedIdentityRecord = serde_json::from_value(damaged).unwrap();
            assert!(matches!(
                row.validate(),
                Err(IdentityIntentError::DigestMismatch)
            ));
        }
        let restored: CreatedIdentityRecord = serde_json::from_value(stored).unwrap();
        restored.validate().unwrap();
        assert_eq!(restored, reset);
        let moved = restored
            .updated(
                CreatedIdentitySpec::new("alpha", "lead"),
                Some(PendingRoleMigration::new("worker")),
                false,
            )
            .unwrap();
        assert!(!moved.model_updated);
    }

    #[test]
    fn selected_model_pending_reset_requires_a_reader_that_understands_it() {
        #[derive(Debug, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        struct PendingAsRelease0923Reads {
            from: ProfileName,
        }
        let previous = br#"{"from":"worker"}"#;
        let mut migration: PendingRoleMigration = serde_json::from_slice(previous).unwrap();
        assert_eq!(migration, PendingRoleMigration::new("worker"));
        assert_eq!(serde_json::to_vec(&migration).unwrap(), previous);
        let prior: PendingAsRelease0923Reads = serde_json::from_slice(previous).unwrap();
        assert_eq!(serde_json::to_vec(&prior).unwrap(), previous);
        migration.model_reset = Some(Box::new(SelectedModelReset {
            session_id: SessionId::new(),
            from: prior.from,
        }));
        let bytes = serde_json::to_vec(&migration).unwrap();
        assert!(
            serde_json::from_slice::<PendingAsRelease0923Reads>(&bytes)
                .unwrap_err()
                .to_string()
                .contains("unknown field `model_reset`")
        );
        assert_eq!(
            serde_json::from_slice::<PendingRoleMigration>(&bytes).unwrap(),
            migration
        );
        let old = alpha_row();
        let new = old
            .clone()
            .with_pending_role_migration(Some(migration))
            .unwrap();
        assert_ne!(old.authority_digest, new.authority_digest);
    }

    #[test]
    fn a_spec_seals_the_model_separately_from_tools_and_keeps_it_on_a_tool_edit() {
        let inherited = CreatedIdentitySpec::new("beta", "worker");
        let mut spec = inherited.clone().with_model_override("gpt-5.4-mini");
        assert!(spec.validate().is_ok());
        assert!(spec.tool_overrides.is_inherit());
        let closed = IdentityToolChoiceGate::closed();
        assert!(closed.admits(None, &spec.tool_overrides));
        assert!(closed.admits(Some(&spec.tool_overrides), &inherited.tool_overrides));
        let mut expected = beta_spec_json();
        expected["model_override"] = serde_json::json!("gpt-5.4-mini");
        assert_eq!(serde_json::to_value(&spec).unwrap(), expected);
        assert_eq!(
            serde_json::from_value::<CreatedIdentitySpec>(expected.clone()).unwrap(),
            spec
        );
        assert_ne!(
            inherited.spec_digest().unwrap(),
            spec.spec_digest().unwrap()
        );
        for plain in [beta_spec_json(), beta_spec_json_with_tool_overrides()] {
            serde_json::from_value::<SpecAsRelease0923Reads>(plain)
                .expect("an inherited row still reads");
        }
        let refused = serde_json::from_value::<SpecAsRelease0923Reads>(expected.clone())
            .expect_err("0.9.23 cannot silently ignore a selected model");
        assert!(
            refused
                .to_string()
                .contains("unknown field `model_override`"),
            "{refused}"
        );
        let mut both = beta_spec_json_with_tool_overrides();
        let plain_tools: CreatedIdentitySpec = serde_json::from_value(both.clone()).unwrap();
        spec.tool_overrides = plain_tools.tool_overrides;
        both["model_override"] = serde_json::json!("gpt-5.4-mini");
        assert_eq!(serde_json::to_value(&spec).unwrap(), both);
        let mut stored = serde_json::from_value::<CreatedIdentitySpec>(both).unwrap();
        assert_eq!(stored.model_override(), Some("gpt-5.4-mini"));
        stored.tool_overrides = IdentityToolOverrides::default();
        assert_eq!(serde_json::to_value(&stored).unwrap(), expected);
        stored.clear_model_override();
        assert_eq!(stored, inherited);
        for value in [
            serde_json::Value::Null,
            serde_json::json!(""),
            serde_json::json!(1),
            serde_json::json!(" padded"),
        ] {
            expected["model_override"] = value;
            assert!(serde_json::from_value::<CreatedIdentitySpec>(expected.clone()).is_err());
        }
        let mut unknown = beta_spec_json();
        unknown["model"] = serde_json::json!("gpt-5.4-mini");
        assert!(serde_json::from_value::<CreatedIdentitySpec>(unknown).is_err());
        let mut nested = beta_spec_json_with_tool_overrides();
        nested["tool_overrides"]["model_override"] = serde_json::json!("gpt-5.4-mini");
        assert!(serde_json::from_value::<CreatedIdentitySpec>(nested).is_err());
    }

    /// A spec's tool overrides are one optional member: a stored spec that
    /// carries it reads, is written back in the form it was stored in, and
    /// has another digest than the same spec without it.
    #[test]
    fn a_spec_reads_and_writes_its_tool_overrides_member() {
        let stored = beta_spec_json_with_tool_overrides();
        let spec: CreatedIdentitySpec =
            serde_json::from_value(stored.clone()).expect("a spec with tool overrides reads");
        assert_eq!(
            serde_json::to_value(&spec).expect("encode the spec"),
            stored,
            "the member is written back as it was stored"
        );
        assert_eq!(
            spec.spec_digest().expect("the spec digest"),
            "sha256:6daf9f3438ee1c25be58f205b5a6d11c058d6f0073c7f5068104c79f08df6cee"
        );
    }

    /// Releases 0.9.18 and 0.9.19 read a spec without the member and refuse
    /// one with it, naming the member: such a row is unreadable there,
    /// never read as the bare profile. So an earlier release does not build
    /// an agent whose record holds an addition, and reads every record that
    /// holds none: what this build writes for a spec with no choice has
    /// exactly the twelve members those releases know.
    #[test]
    fn release_0918_refuses_a_spec_that_carries_tool_overrides() {
        serde_json::from_value::<SpecAsRelease0918Reads>(beta_spec_json())
            .expect("an earlier release reads a spec without the member");
        let refusal =
            serde_json::from_value::<SpecAsRelease0918Reads>(beta_spec_json_with_tool_overrides())
                .expect_err("an earlier release refuses a spec with the member");
        assert!(
            refusal
                .to_string()
                .contains("unknown field `tool_overrides`"),
            "{refusal}"
        );
        let written = serde_json::to_value(CreatedIdentitySpec::new("beta", "worker"))
            .expect("encode a spec with no choice");
        let members: Vec<&str> = written
            .as_object()
            .expect("a spec is an object")
            .keys()
            .map(String::as_str)
            .collect();
        let mut known = vec![
            "identity",
            "profile",
            "addressability",
            "display_name",
            "labels",
            "context",
            "additional_instructions",
            "initial_message",
            "runtime_mode_override",
            "backend",
            "binding",
            "placement",
        ];
        known.sort_unstable();
        let mut written_members = members;
        written_members.sort_unstable();
        assert_eq!(
            written_members, known,
            "a spec with no choice is written with exactly the members an earlier release reads"
        );
        serde_json::from_value::<SpecAsRelease0918Reads>(written)
            .expect("an earlier release reads what this build writes for a spec with no choice");
    }

    /// A family's name is the name of its switch in a profile's tool
    /// configuration and its key in a spec's stored form, and a switch's
    /// name is its stored value: one spelling each, read back by `parse`.
    #[test]
    fn a_tool_family_is_named_as_its_switch_in_a_profiles_tool_configuration() {
        let tools =
            serde_json::to_value(crate::profile::ToolConfig::default()).expect("encode the tools");
        let all: &'static [IdentityToolFamily] = IdentityToolFamily::ALL;
        assert_eq!(
            all.len(),
            8,
            "the eight family switches of a tool configuration"
        );
        for family in all.iter().copied() {
            assert_eq!(
                tools.get(family.token()),
                Some(&serde_json::json!(false)),
                "{} is a switch of a profile's tool configuration",
                family.token()
            );
            assert_eq!(
                serde_json::to_value(family).expect("encode the family"),
                serde_json::json!(family.token())
            );
            assert_eq!(IdentityToolFamily::parse(family.token()), Some(family));
        }
        assert_eq!(IdentityToolFamily::parse("web_search"), None);
        let mut ordered = IdentityToolFamily::ALL.to_vec();
        ordered.sort();
        assert_eq!(
            ordered
                .into_iter()
                .map(IdentityToolFamily::token)
                .collect::<Vec<_>>(),
            [
                "builtins",
                "comms",
                "image_generation",
                "memory",
                "mob",
                "schedule",
                "shell",
                "workgraph"
            ],
            "families order by their names"
        );
        let switch = IdentityToolSwitch::Enable;
        assert_eq!(
            serde_json::to_value(switch).expect("encode the switch"),
            serde_json::json!(switch.token())
        );
        assert_eq!(IdentityToolSwitch::parse(switch.token()), Some(switch));
        assert_eq!(IdentityToolSwitch::parse("inherit"), None);
        // The type has no removing value: the word names no switch, and a
        // stored switch of that name does not decode.
        assert_eq!(IdentityToolSwitch::parse("disable"), None);
        assert!(
            serde_json::from_value::<IdentityToolSwitch>(serde_json::json!("disable"))
                .is_err_and(|refusal| refusal.to_string().contains("unknown variant `disable`"))
        );
    }

    /// The overrides a host builds in code are the ones a row stores: the
    /// builder sets the member, the empty value writes no key, and the
    /// accessors read each family's switch.
    #[test]
    fn tool_overrides_built_in_code_are_the_stored_ones() {
        let overrides = IdentityToolOverrides::from_families([
            (IdentityToolFamily::Shell, IdentityToolSwitch::Enable),
            (IdentityToolFamily::Memory, IdentityToolSwitch::Enable),
        ]);
        assert!(!overrides.is_inherit());
        assert_eq!(
            overrides.switch_of(IdentityToolFamily::Shell),
            Some(IdentityToolSwitch::Enable)
        );
        assert_eq!(overrides.switch_of(IdentityToolFamily::Builtins), None);
        assert_eq!(overrides.families().len(), 2);
        let spec = CreatedIdentitySpec::new("beta", "worker").with_tool_overrides(overrides);
        assert_eq!(
            serde_json::to_value(&spec).expect("encode the spec"),
            beta_spec_json_with_tool_overrides()
        );
        spec.validate().expect("the overrides are held");

        let reset = spec.with_tool_overrides(IdentityToolOverrides::default());
        assert!(reset.tool_overrides.is_inherit());
        assert_eq!(reset, CreatedIdentitySpec::new("beta", "worker"));
        assert_eq!(
            serde_json::to_value(&reset).expect("encode the spec"),
            beta_spec_json(),
            "a reset spec is written as one that never held the member"
        );
    }

    /// The resolver is the build's rule on a profile's tool configuration:
    /// a family the overrides name is switched on, every other follows the
    /// profile; a gated family switched on stays behind the configuration's
    /// own grant gate; the deny list and the read-only flag are not
    /// touched; and an override the spec refuses resolves as none.
    #[test]
    fn the_resolver_switches_the_named_families_and_follows_the_profile_in_the_rest() {
        use crate::profile::ToolConfig;
        use std::collections::BTreeSet;
        let definition = definition_with_profile_tools("shell = true");
        let mut profile_tools = ToolConfig {
            comms: true,
            shell: true,
            mob: true,
            read_only: true,
            deny: vec!["spawn_member".to_string()],
            ..ToolConfig::default()
        };
        profile_tools.grant_gated.families =
            BTreeSet::from(["shell".to_string(), "schedule".to_string()]);

        let resolved = IdentityToolOverrides::from_families([
            (IdentityToolFamily::Schedule, IdentityToolSwitch::Enable),
            (IdentityToolFamily::Memory, IdentityToolSwitch::Enable),
        ])
        .resolve_tools(&profile_tools, &definition);
        let mut expected = profile_tools.clone();
        expected.schedule = true;
        expected.memory = true;
        assert_eq!(
            resolved, expected,
            "the shell stays as the profile has it, and both gated families stay gated"
        );

        assert_eq!(
            IdentityToolOverrides::default().resolve_tools(&profile_tools, &definition),
            profile_tools,
            "no override: the profile's own configuration"
        );
        let bare = ToolConfig {
            comms: true,
            ..ToolConfig::default()
        };
        let refused = IdentityToolOverrides::from_families([
            (IdentityToolFamily::Comms, IdentityToolSwitch::Enable),
            (IdentityToolFamily::Mob, IdentityToolSwitch::Enable),
        ]);
        assert!(refused.validate().is_err());
        assert_eq!(
            refused.resolve_tools(&bare, &definition),
            bare,
            "an override the spec refuses resolves as none"
        );
    }

    /// The names of the built-in family's tools, as this build mounts
    /// them, in ascending order.
    fn builtin_tool_names() -> Vec<&'static str> {
        let mut names = identity_single_tool_names(IdentityToolFamily::Builtins)
            .expect("the built-in family has its table");
        names.sort_unstable();
        names.dedup();
        assert!(names.len() >= 3, "the rows need three tools: {names:?}");
        names
    }

    /// A spec holds the single tools its identity adds beside its
    /// families: written in ascending order, each member only when it
    /// holds something, and read back as written. A value with families
    /// alone has the bytes it had before the member existed.
    #[test]
    fn a_spec_reads_and_writes_the_single_tools_it_adds() {
        let names = builtin_tool_names();
        let (first, second) = (names[0], names[1]);
        let tools_only = IdentityToolOverrides::default().with_tools([second, first, second]);
        assert!(!tools_only.is_inherit());
        assert_eq!(
            serde_json::to_value(&tools_only).expect("a value"),
            serde_json::json!({"tools": [first, second]})
        );
        let both = IdentityToolOverrides::from_families([(
            IdentityToolFamily::Shell,
            IdentityToolSwitch::Enable,
        )])
        .with_tools([first]);
        let written = serde_json::to_value(&both).expect("a value");
        assert_eq!(
            written,
            serde_json::json!({"families": {"shell": "enable"}, "tools": [first]})
        );
        assert_eq!(
            serde_json::from_value::<IdentityToolOverrides>(written).expect("it reads back"),
            both
        );
        let families_only = IdentityToolOverrides::from_families([(
            IdentityToolFamily::Shell,
            IdentityToolSwitch::Enable,
        )]);
        assert_eq!(
            serde_json::to_string(&families_only).expect("a value"),
            r#"{"families":{"shell":"enable"}}"#
        );
        let mut stored = beta_spec_json();
        stored["tool_overrides"] = serde_json::json!({"tools": [first, second]});
        assert_eq!(
            spec_refusal(stored),
            None,
            "a spec that adds two tools is held"
        );
    }

    /// The added tools have one spelling, and only a tool of a family
    /// whose tools are added one by one is held.
    #[test]
    fn a_spec_refuses_the_single_tools_no_identity_may_add() {
        let names = builtin_tool_names();
        let (first, second) = (names[0], names[1]);
        for (tools, named) in [
            (serde_json::json!([second, first]), "ascending order"),
            (serde_json::json!([first, first]), "ascending order"),
            (serde_json::json!([""]), "empty name"),
            (serde_json::json!([]), "adds no tool"),
            (serde_json::json!({"add": [first]}), "invalid type"),
            (
                serde_json::json!(["no_such_tool"]),
                "not one an identity adds by itself",
            ),
        ] {
            let mut stored = beta_spec_json();
            stored["tool_overrides"] = serde_json::json!({ "tools": tools.clone() });
            let refusal = spec_refusal(stored).unwrap_or_else(|| panic!("{tools} is refused"));
            assert!(refusal.contains(named), "{tools}: {refusal}");
        }
        // A tool of a family that has no table is added with its family or
        // not at all.
        let shell_tool = meerkat::tool_family_names("shell")
            .and_then(|names| names.first().copied())
            .expect("the shell family has a tool");
        let mut stored = beta_spec_json();
        stored["tool_overrides"] = serde_json::json!({ "tools": [shell_tool] });
        assert!(
            spec_refusal(stored)
                .is_some_and(|refusal| refusal.contains("not one an identity adds by itself")),
            "{shell_tool}"
        );
        assert_eq!(
            identity_single_tool_family(first),
            Some(IdentityToolFamily::Builtins)
        );
        assert_eq!(identity_single_tool_family(shell_tool), None);
        assert_eq!(identity_single_tool_names(IdentityToolFamily::Shell), None);
    }

    /// The build's rule for a single tool: where the profile has the
    /// tool's family off, the family is mounted with every other tool its
    /// switch can mount denied, the skill tools and the model switch tool
    /// included, which are not added one by one; where the profile has it
    /// on, nothing changes. A profile's own deny list is kept, and nothing
    /// else of the configuration moves.
    #[test]
    fn a_single_tool_is_mounted_without_the_rest_of_its_family() {
        use crate::profile::ToolConfig;
        let names = builtin_tool_names();
        let (first, second) = (names[0], names[1]);
        let definition = definition_with_profile_tools("");
        let off = ToolConfig {
            comms: true,
            deny: vec![second.to_owned()],
            ..ToolConfig::default()
        };
        let adds = IdentityToolOverrides::default().with_tools([first]);
        let resolved = adds.resolve_tools(&off, &definition);
        assert!(resolved.builtins, "the family is mounted");
        let denied: BTreeSet<&str> = resolved.deny.iter().map(String::as_str).collect();
        let switch_names: BTreeSet<&str> = meerkat::BUILTINS_SWITCH_TOOL_FAMILIES
            .iter()
            .filter_map(|vocabulary| meerkat::tool_family_names(vocabulary))
            .flatten()
            .collect();
        assert!(
            switch_names.contains("brain_swap")
                && switch_names.contains("load_skill")
                && !names.contains(&"brain_swap")
                && !names.contains(&"load_skill"),
            "the switch can mount tools that are not added one by one"
        );
        let expected: BTreeSet<&str> = switch_names
            .iter()
            .copied()
            .filter(|name| *name != first)
            .collect();
        assert_eq!(
            denied, expected,
            "every other tool the family's switch can mount is denied"
        );
        assert_eq!(
            resolved.deny.len(),
            expected.len(),
            "no name is denied twice"
        );
        assert_eq!(
            ToolConfig {
                builtins: false,
                deny: off.deny.clone(),
                ..resolved
            },
            off,
            "nothing else of the configuration moved"
        );

        let on = ToolConfig {
            builtins: true,
            ..off.clone()
        };
        assert_eq!(
            adds.resolve_tools(&on, &definition),
            on,
            "a family the profile gives is left as it is"
        );
        // An identity that enables the family holds all of it, whatever it
        // adds beside.
        let whole = IdentityToolOverrides::from_families([(
            IdentityToolFamily::Builtins,
            IdentityToolSwitch::Enable,
        )])
        .with_tools([first]);
        assert_eq!(whole.resolve_tools(&off, &definition), on);
        assert_eq!(
            IdentityToolOverrides::default().resolve_tools(&off, &definition),
            off,
            "no choice is the profile"
        );
        // A name the spec refuses adds nothing to a build.
        let stray = IdentityToolOverrides::default().with_tools(["no_such_tool"]);
        assert!(stray.validate().is_err());
        assert_eq!(stray.resolve_tools(&off, &definition), off);
    }

    /// The names an identity's overrides give beyond its profile are the
    /// build rule's own difference: every tool of a family the overrides
    /// switch on where the profile has it off, exactly the added names
    /// where they add single tools of such a family, and nothing of a
    /// family the profile gives, of a family the definition does not
    /// offer, of a name the profile denies, or of no choice.
    #[test]
    fn the_names_beyond_the_profile_are_what_the_overrides_alone_mount() {
        use crate::profile::ToolConfig;
        let names_of = |vocabularies: &[&str]| -> BTreeSet<&'static str> {
            vocabularies
                .iter()
                .filter_map(|vocabulary| meerkat::tool_family_names(vocabulary))
                .flatten()
                .collect()
        };
        let shell = names_of(&["shell"]);
        // Every tool the built-in switch can mount, the ones that are not
        // added one by one included.
        let builtins = names_of(meerkat::BUILTINS_SWITCH_TOOL_FAMILIES);
        assert!(shell.contains("shell") && builtins.contains("datetime"));
        assert!(
            builtins.contains("brain_swap") && builtins.contains("load_skill"),
            "a whole enable's names hold the model switch tool and the skill tools"
        );
        let offering = definition_with_profile_tools("shell = true");
        let bare = definition_with_profile_tools("");
        let off = ToolConfig {
            comms: true,
            ..ToolConfig::default()
        };
        let family =
            |family| IdentityToolOverrides::from_families([(family, IdentityToolSwitch::Enable)]);

        // A family switched on where the profile has it off: all of it.
        assert_eq!(
            family(IdentityToolFamily::Shell).tool_names_beyond_the_profile(&off, &offering),
            shell
        );
        assert_eq!(
            family(IdentityToolFamily::Builtins).tool_names_beyond_the_profile(&off, &bare),
            builtins
        );
        // Two families: the names of both.
        let both = IdentityToolOverrides::from_families([
            (IdentityToolFamily::Shell, IdentityToolSwitch::Enable),
            (IdentityToolFamily::Builtins, IdentityToolSwitch::Enable),
        ]);
        assert_eq!(
            both.tool_names_beyond_the_profile(&off, &offering),
            shell.union(&builtins).copied().collect()
        );
        // A family the profile gives: nothing of it.
        let with_shell = ToolConfig {
            shell: true,
            ..off.clone()
        };
        assert_eq!(
            both.tool_names_beyond_the_profile(&with_shell, &offering),
            builtins
        );
        // A family the definition does not offer is not mounted: nothing.
        assert_eq!(
            family(IdentityToolFamily::Shell).tool_names_beyond_the_profile(&off, &bare),
            BTreeSet::new()
        );
        // Single tools of a family the profile has off: exactly the added.
        let adds = IdentityToolOverrides::default().with_tools(["datetime"]);
        assert_eq!(
            adds.tool_names_beyond_the_profile(&off, &bare),
            BTreeSet::from(["datetime"])
        );
        // Where the profile gives the family, the addition gives nothing.
        let with_builtins = ToolConfig {
            builtins: true,
            ..off.clone()
        };
        assert_eq!(
            adds.tool_names_beyond_the_profile(&with_builtins, &bare),
            BTreeSet::new()
        );
        // A name the profile denies is not mounted by an addition of it.
        let denying = ToolConfig {
            deny: vec!["datetime".to_owned()],
            ..off.clone()
        };
        assert_eq!(
            adds.tool_names_beyond_the_profile(&denying, &bare),
            BTreeSet::new()
        );
        // No choice: nothing, whatever the profile.
        for profile_tools in [&off, &with_shell, &with_builtins] {
            assert_eq!(
                IdentityToolOverrides::default()
                    .tool_names_beyond_the_profile(profile_tools, &offering),
                BTreeSet::new()
            );
        }
    }

    /// What is kept from a child of a store-owned member is every tool a
    /// row could give beyond the profile, whatever a row holds: every name
    /// the switch of each family the profile has off can mount. It holds
    /// what every overrides value gives under every definition, so a row
    /// that handed a tool back changes nothing for a child; and it holds
    /// nothing of a family the profile gives, of the comms family or of
    /// the mob family.
    #[test]
    fn what_a_row_could_give_beyond_the_profile_holds_what_every_row_gives() {
        use crate::profile::ToolConfig;
        let names_of = |vocabularies: &[&str]| -> BTreeSet<&'static str> {
            vocabularies
                .iter()
                .filter_map(|vocabulary| meerkat::tool_family_switch_names(vocabulary))
                .flatten()
                .collect()
        };
        let offering = definition_with_profile_tools("shell = true");
        let bare = definition_with_profile_tools("");
        let off = ToolConfig::default();
        let could = IdentityToolOverrides::tool_names_overrides_can_give_beyond(&off);
        // The handover tool is mounted with the compactor, outside the
        // memory switch: no override brings it, so it is never among the
        // names kept from a child.
        assert!(
            !could.contains(meerkat_core::COMPACTION_HANDOVER_TOOL_NAME),
            "{could:?}"
        );
        assert_eq!(
            could,
            names_of(&[
                "tasks",
                "utility",
                "skills",
                "brain_swap",
                "shell",
                "memory",
                "workgraph",
                "schedule",
                "image_generation",
            ]),
            "every name of every family an override can switch on"
        );
        assert!(
            could.is_disjoint(&names_of(&["comms"])),
            "no override switches the comms family"
        );
        // A superset of what a row gives, in every state of the row.
        let adds = IdentityToolOverrides::default().with_tools(["datetime"]);
        let every_family = IdentityToolOverrides::from_families(
            [
                IdentityToolFamily::Builtins,
                IdentityToolFamily::Shell,
                IdentityToolFamily::Memory,
                IdentityToolFamily::Workgraph,
                IdentityToolFamily::Schedule,
                IdentityToolFamily::ImageGeneration,
            ]
            .map(|family| (family, IdentityToolSwitch::Enable)),
        );
        for overrides in [&IdentityToolOverrides::default(), &adds, &every_family] {
            for definition in [&offering, &bare] {
                assert!(
                    overrides
                        .tool_names_beyond_the_profile(&off, definition)
                        .is_subset(&could),
                    "{overrides:?}"
                );
            }
        }
        // The added tool is kept from a child whether the row holds it or
        // handed it back.
        assert!(could.contains("datetime") && could.contains("brain_swap"));
        // A family the profile gives: nothing of it, since a child may
        // hold what the profile gives.
        let with_builtins_and_shell = ToolConfig {
            builtins: true,
            shell: true,
            ..ToolConfig::default()
        };
        assert_eq!(
            IdentityToolOverrides::tool_names_overrides_can_give_beyond(&with_builtins_and_shell),
            names_of(&["memory", "workgraph", "schedule", "image_generation"])
        );
    }

    /// One rule resolves what a build mounts: for every family and both
    /// states of the profile, the enable of the family is the profile with
    /// that family's switch on (the comms and the mob families as the
    /// profile has them), and no override is the profile.
    #[test]
    fn the_resolver_is_the_profile_with_each_enabled_family_on() {
        use crate::profile::ToolConfig;
        fn switch(tools: &mut ToolConfig, family: IdentityToolFamily) -> &mut bool {
            match family {
                IdentityToolFamily::Builtins => &mut tools.builtins,
                IdentityToolFamily::Shell => &mut tools.shell,
                IdentityToolFamily::Comms => &mut tools.comms,
                IdentityToolFamily::Memory => &mut tools.memory,
                IdentityToolFamily::Workgraph => &mut tools.workgraph,
                IdentityToolFamily::Mob => &mut tools.mob,
                IdentityToolFamily::Schedule => &mut tools.schedule,
                IdentityToolFamily::ImageGeneration => &mut tools.image_generation,
            }
        }
        let definition = definition_with_profile_tools(
            "shell = true\nimage_generation = true\nworkgraph = true",
        );
        for family in IdentityToolFamily::ALL.iter().copied() {
            for profile_has in [false, true] {
                let mut profile = ToolConfig::default();
                *switch(&mut profile, family) = profile_has;
                let enabled =
                    IdentityToolOverrides::from_families([(family, IdentityToolSwitch::Enable)]);
                let mut expected = profile.clone();
                if !matches!(family, IdentityToolFamily::Comms | IdentityToolFamily::Mob) {
                    *switch(&mut expected, family) = true;
                }
                assert_eq!(
                    enabled.resolve_tools(&profile, &definition),
                    expected,
                    "{family:?}, the profile has it: {profile_has}"
                );
                assert_eq!(
                    IdentityToolOverrides::default().resolve_tools(&profile, &definition),
                    profile,
                    "{family:?}: no override is the profile"
                );
            }
        }
    }

    /// The gate lets a write through as far as it is opened: closed, only
    /// a write that leaves the choice as it is; for single tools, a write
    /// that leaves the families as they are; whole, every write.
    #[test]
    fn the_gate_admits_as_far_as_it_is_opened() {
        let names = builtin_tool_names();
        let shell = IdentityToolOverrides::from_families([(
            IdentityToolFamily::Shell,
            IdentityToolSwitch::Enable,
        )]);
        let shell_and_tool = shell.clone().with_tools([names[0]]);
        let tool = IdentityToolOverrides::default().with_tools([names[0]]);
        let none = IdentityToolOverrides::default();
        let closed = IdentityToolChoiceGate::closed();
        let single = IdentityToolChoiceGate::single_tools();
        let whole = IdentityToolChoiceGate::whole();
        assert!(closed.is_closed() && !single.is_closed() && !whole.is_closed());
        assert_eq!(IdentityToolChoiceGate::default(), closed);
        for (gate, before, after, admitted) in [
            (closed, None, &none, true),
            (closed, None, &tool, false),
            (closed, Some(&tool), &tool, true),
            (closed, Some(&tool), &none, false),
            (single, None, &none, true),
            (single, None, &tool, true),
            (single, None, &shell, false),
            (single, None, &shell_and_tool, false),
            (single, Some(&none), &tool, true),
            (single, Some(&tool), &none, true),
            (single, Some(&shell), &shell_and_tool, true),
            (single, Some(&shell_and_tool), &shell, true),
            (single, Some(&tool), &shell_and_tool, false),
            (single, Some(&shell), &none, false),
            (whole, None, &shell_and_tool, true),
            (whole, Some(&shell), &none, true),
        ] {
            assert_eq!(
                gate.admits(before, after),
                admitted,
                "{gate:?}: {before:?} -> {after:?}"
            );
        }
    }

    /// A mob definition of one inline profile, `worker`, whose tool
    /// configuration is `tools` (TOML lines) beside the comms family.
    fn definition_with_profile_tools(tools: &str) -> crate::definition::MobDefinition {
        crate::definition::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"tools\"\n\n[profiles.worker]\nmodel = \"claude-sonnet-4-5\"\n\n\
             [profiles.worker.tools]\ncomms = true\n{tools}\n"
        ))
        .expect("a definition of one profile")
    }

    /// The mob's definition bounds what the resolver switches on. The
    /// shell, the image generation and the WorkGraph families are switched
    /// on only under a definition in which a profile has them on, or is
    /// bound by reference to a realm profile; the built-in tools, the
    /// memory and the schedule families under every definition.
    #[test]
    fn the_resolver_sets_aside_an_enable_the_definition_does_not_offer() {
        use crate::profile::ToolConfig;
        let bare = ToolConfig {
            comms: true,
            ..ToolConfig::default()
        };
        let every_enable = IdentityToolOverrides::from_families([
            (IdentityToolFamily::Builtins, IdentityToolSwitch::Enable),
            (IdentityToolFamily::Shell, IdentityToolSwitch::Enable),
            (IdentityToolFamily::Memory, IdentityToolSwitch::Enable),
            (IdentityToolFamily::Workgraph, IdentityToolSwitch::Enable),
            (IdentityToolFamily::Schedule, IdentityToolSwitch::Enable),
            (
                IdentityToolFamily::ImageGeneration,
                IdentityToolSwitch::Enable,
            ),
        ]);
        let always_offered = ToolConfig {
            builtins: true,
            memory: true,
            schedule: true,
            ..bare.clone()
        };

        let none = definition_with_profile_tools("");
        assert_eq!(
            every_enable.resolve_tools(&bare, &none),
            always_offered,
            "no profile has the shell, the image generation or the WorkGraph family"
        );
        for (line, family) in [
            ("shell = true", IdentityToolFamily::Shell),
            (
                "image_generation = true",
                IdentityToolFamily::ImageGeneration,
            ),
            ("workgraph = true", IdentityToolFamily::Workgraph),
        ] {
            let offering = definition_with_profile_tools(line);
            for other in IdentityToolFamily::ALL {
                let bounded = matches!(
                    other,
                    IdentityToolFamily::Shell
                        | IdentityToolFamily::ImageGeneration
                        | IdentityToolFamily::Workgraph
                );
                assert_eq!(
                    other.offered_by(&offering),
                    !bounded || *other == family,
                    "{other:?} under a definition whose profile has `{line}`"
                );
            }
            let mut expected = always_offered.clone();
            match family {
                IdentityToolFamily::Shell => expected.shell = true,
                IdentityToolFamily::ImageGeneration => expected.image_generation = true,
                _ => expected.workgraph = true,
            }
            assert_eq!(
                every_enable.resolve_tools(&bare, &offering),
                expected,
                "{line}"
            );
        }

        let mut by_reference = none;
        by_reference.profiles.insert(
            ProfileName::from("shared"),
            crate::profile::ProfileBinding::RealmRef {
                realm_profile: "shared".to_string(),
            },
        );
        assert_eq!(
            every_enable.resolve_tools(&bare, &by_reference),
            ToolConfig {
                shell: true,
                image_generation: true,
                workgraph: true,
                ..always_offered
            },
            "a profile bound by reference may have any family: each is offered"
        );
    }

    /// [`beta_spec_json`] with `families` as its tool overrides' families.
    fn beta_spec_json_overriding(families: serde_json::Value) -> serde_json::Value {
        let mut stored = beta_spec_json();
        stored["tool_overrides"] = serde_json::json!({ "families": families });
        stored
    }

    /// Why `stored` is no spec a row may hold: the refusal of its read, or
    /// of the read spec's validation. `None` for a spec that reads and
    /// validates.
    fn spec_refusal(stored: serde_json::Value) -> Option<String> {
        match serde_json::from_value::<CreatedIdentitySpec>(stored) {
            Ok(spec) => spec.validate().err().map(|refusal| refusal.to_string()),
            Err(refusal) => Some(refusal.to_string()),
        }
    }

    /// The spec holds an override only for a family an identity may switch
    /// on, under one spelling: the comms and the mob families are refused,
    /// as are an explicit `inherit`, a name that is no family and a member
    /// that overrides nothing. A `disable` is no value of the stored type:
    /// it does not decode, for any family. Every other family switched on
    /// is held.
    #[test]
    fn a_spec_refuses_the_tool_overrides_no_identity_may_hold() {
        for (families, named) in [
            (serde_json::json!({"comms": "enable"}), "comms family"),
            (
                serde_json::json!({"comms": "disable"}),
                "unknown variant `disable`",
            ),
            (serde_json::json!({"mob": "enable"}), "mob family"),
            (
                serde_json::json!({"mob": "disable"}),
                "unknown variant `disable`",
            ),
            (
                serde_json::json!({"shell": "enable", "mob": "enable"}),
                "mob family",
            ),
            (
                serde_json::json!({"shell": "inherit"}),
                "unknown variant `inherit`",
            ),
            (
                serde_json::json!({"web_search": "enable"}),
                "unknown variant `web_search`",
            ),
            (serde_json::json!({}), "overrides no tool family"),
        ] {
            let refusal = spec_refusal(beta_spec_json_overriding(families.clone()))
                .unwrap_or_else(|| panic!("{families} is refused"));
            assert!(refusal.contains(named), "{families}: {refusal}");
        }
        let mut no_families = beta_spec_json();
        no_families["tool_overrides"] = serde_json::json!({});
        assert!(
            spec_refusal(no_families)
                .is_some_and(|refusal| refusal.contains("overrides no tool family")),
            "a member that holds nothing is refused"
        );
        let mut later_member = beta_spec_json_overriding(serde_json::json!({"shell": "enable"}));
        later_member["tool_overrides"]["deny"] = serde_json::json!(["shell"]);
        assert!(
            spec_refusal(later_member)
                .is_some_and(|refusal| refusal.contains("unknown field `deny`")),
            "a key of the member this build does not know is refused"
        );

        for family in [
            "builtins",
            "shell",
            "memory",
            "workgraph",
            "schedule",
            "image_generation",
        ] {
            assert_eq!(
                spec_refusal(beta_spec_json_overriding(
                    serde_json::json!({ family: "enable" })
                )),
                None,
                "{family}: enable is held"
            );
            let refusal = spec_refusal(beta_spec_json_overriding(
                serde_json::json!({ family: "disable" }),
            ))
            .unwrap_or_else(|| panic!("{family}: disable is refused"));
            assert!(
                refusal.contains("unknown variant `disable`"),
                "{family}: {refusal}"
            );
            // The enable beside it is of ANOTHER family: one key written
            // twice would keep its later value alone, and the row would ask
            // about an enable.
            let neighbour = if family == "builtins" {
                "memory"
            } else {
                "builtins"
            };
            let beside_an_enable = spec_refusal(beta_spec_json_overriding(
                serde_json::json!({ family: "disable", neighbour: "enable" }),
            ))
            .unwrap_or_else(|| {
                panic!("{family}: a disable beside an enable of {neighbour} is refused whole")
            });
            assert!(
                beside_an_enable.contains("unknown variant `disable`"),
                "{family} beside {neighbour}: {beside_an_enable}"
            );
        }
    }

    /// A placed identity's spec holds no tool overrides: its member is not
    /// built from its row here, so a member the row cannot reach is refused,
    /// never ignored. A spec bound to a session holds them.
    #[test]
    fn a_placed_identitys_spec_holds_no_tool_overrides() {
        let overriding = |spec: CreatedIdentitySpec| {
            let mut stored = serde_json::to_value(&spec).expect("encode the spec");
            stored["tool_overrides"] = serde_json::json!({"families": {"shell": "enable"}});
            stored
        };
        let placed = CreatedIdentitySpec::new("beta", "worker")
            .with_placement(meerkat_contracts::WireHostRef("host-peer".to_string()));
        placed.validate().expect("a placed spec with no override");
        let refusal = spec_refusal(overriding(placed)).expect("a placed spec with overrides");
        assert_eq!(
            refusal,
            "invalid store-owned identity row: tool overrides are not held for a placed or \
             externally bound identity: its member is not built from its row here",
            "the refusal's text, as a caller reads it"
        );
        let bound = CreatedIdentitySpec::new("beta", "worker")
            .with_binding(meerkat_contracts::WireRuntimeBinding::Session);
        assert_eq!(
            spec_refusal(overriding(bound)),
            None,
            "a session-bound spec holds overrides"
        );
    }

    /// Equal overrides have equal bytes: the member is the spec's last key
    /// and its families are written in the order of their names, whatever
    /// order they were stored or set in.
    #[test]
    fn equal_tool_overrides_have_equal_bytes_and_digests() {
        let stored = |families: &str| {
            format!(
                r#"{{"identity":"beta","profile":"worker","tool_overrides":{{"families":{{{families}}}}}}}"#
            )
        };
        let one: CreatedIdentitySpec =
            serde_json::from_str(&stored(r#""shell":"enable","memory":"enable""#))
                .expect("a spec with tool overrides reads");
        let other: CreatedIdentitySpec =
            serde_json::from_str(&stored(r#""memory":"enable","shell":"enable""#))
                .expect("a spec with tool overrides reads");
        assert_eq!(one, other);
        let bytes = serde_json::to_string(&one).expect("encode the spec");
        assert_eq!(
            bytes,
            serde_json::to_string(&other).expect("encode the spec")
        );
        assert!(
            bytes.ends_with(
                r#""placement":null,"tool_overrides":{"families":{"memory":"enable","shell":"enable"}}}"#
            ),
            "{bytes}"
        );
        assert_eq!(
            one.spec_digest().expect("the spec digest"),
            other.spec_digest().expect("the spec digest")
        );
        assert_eq!(
            one.spec_digest().expect("the spec digest"),
            "sha256:6daf9f3438ee1c25be58f205b5a6d11c058d6f0073c7f5068104c79f08df6cee"
        );
    }

    /// The row's stored form with its spec's tool overrides is pinned: the
    /// member inside the spec, and the authority digest and the spec digest
    /// over it. The row reads as written, its seal covers the member, and a
    /// row whose member this build refuses is unreadable for its identity
    /// alone. The pinned row is [`alpha_row`] without its placement: a
    /// placed identity's spec holds no tool overrides.
    #[test]
    fn the_v2_row_schema_with_tool_overrides_is_pinned() {
        let mut stored = serde_json::to_value(alpha_row()).expect("encode the row");
        stored["spec"]["placement"] = serde_json::Value::Null;
        stored["spec"]["tool_overrides"] =
            serde_json::json!({"families": {"memory": "enable", "shell": "enable"}});
        stored["authority_digest"] = serde_json::json!(
            "sha256:3daa7bb8dadaefba98ead700e396979b0824713af3f2c11f3b07cc05dbf24fe9"
        );
        let observed =
            classify_created_identity_row(&serde_json::to_vec(&stored).expect("encode the row"));
        let Some(CreatedIdentityObservation::Created(row)) = observed else {
            panic!("the row with tool overrides reads: {observed:?}");
        };
        assert_eq!(serde_json::to_value(&row).expect("encode the row"), stored);
        assert_eq!(
            row.spec_digest().expect("the spec digest"),
            Some(
                "sha256:767f65988635bd016a34e44b8e8d59fea30a7b8838c92659aa4cdb00ca0aba97"
                    .to_string()
            )
        );
        assert_ne!(
            row.authority_digest,
            alpha_row().authority_digest,
            "the seal covers the member"
        );

        let mut forged = stored.clone();
        forged["spec"]["tool_overrides"]["families"]
            .as_object_mut()
            .expect("the families")
            .remove("shell");
        assert!(matches!(
            classify_created_identity_row(&serde_json::to_vec(&forged).expect("encode")),
            Some(CreatedIdentityObservation::Unreadable { .. })
        ));
        // A row whose spec names a `disable` is no row this build reads: the
        // stored type has no such value, whoever wrote the row.
        let mut removing = stored.clone();
        removing["spec"]["tool_overrides"]["families"]["shell"] = serde_json::json!("disable");
        let Some(CreatedIdentityObservation::Unreadable { detail, .. }) =
            classify_created_identity_row(&serde_json::to_vec(&removing).expect("encode"))
        else {
            panic!("a row that holds a disable is unreadable");
        };
        assert!(detail.contains("unknown variant `disable`"), "{detail}");
        let mut comms = stored.clone();
        comms["spec"]["tool_overrides"]["families"]["comms"] = serde_json::json!("enable");
        let Some(CreatedIdentityObservation::Unreadable { detail, .. }) =
            classify_created_identity_row(&serde_json::to_vec(&comms).expect("encode"))
        else {
            panic!("a row that switches the comms family is unreadable");
        };
        assert!(detail.contains("comms family"), "{detail}");
        let mut placed = stored;
        placed["spec"]["placement"] = serde_json::json!("host-peer");
        let Some(CreatedIdentityObservation::Unreadable { detail, .. }) =
            classify_created_identity_row(&serde_json::to_vec(&placed).expect("encode"))
        else {
            panic!("a placed identity's row with tool overrides is unreadable");
        };
        assert!(detail.contains("placed or externally bound"), "{detail}");
    }
}
