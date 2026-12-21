//! The read of an agent's tools (`meta/identity/tools`): for each tool
//! family, what is stored, what the next build mounts, what the agent has
//! mounted now, and whether it can be used. It reads; it wakes no agent,
//! builds nothing and writes nothing.
//!
//! Four states are kept apart for each unit, because they are four facts
//! with four sources and none stands in for another:
//!
//! - `override`: what the agent's record stores for the family (`inherit`
//!   or `enable`; no record stores `disable`), read from the row whose
//!   `spec_digest` and `spec_revision` the answer carries. A change of the
//!   overrides alone
//!   moves both. They are the row's: Core's digest of the row's spec, the
//!   digest every surface names for an agent. The digest of a REGISTERED
//!   row ([`crate::identity_first::registered_spec_digest`]) does not cover
//!   the overrides and is not this one.
//! - `resolved`: what the agent's next build mounts: the override over the
//!   profile's switch as it is now (`preset`), with what holds whatever the
//!   switch says named as a `lock` (the profile's deny list, its read-only
//!   flag, its tool grant gate, a family the host does not compose).
//! - `active`: what the agent's member has mounted now. `live` is read
//!   from its session in this process; `recorded` is its last build's
//!   tools, with that build's time, for a member that is not materialized;
//!   `none` when neither is known.
//! - `usable`: whether a mounted family can be called now. Only a live
//!   member says `yes`.
//!
//! So a family is on for an agent only where `active` is `on` from a
//! `live` source and `usable` is `yes`. A stored `enable`, a resolved
//! `on`, and a recorded build are each something else, and say so.
//!
//! One fact of a host the read does not ask. A host that records the tool
//! surface of its members (the host of an installed application does)
//! builds a member it holds a record for with the native tools that record
//! names and no others. There, and for such a member, a tool choice takes
//! effect only for the native tools the member's record names: `resolved`
//! is what the stored choice and the profile give, a tool the record does
//! not name is left out of the build whatever `resolved` says, and
//! `active` is what a build has. For a member the host names no set of
//! tools for (it holds no record for that member yet, for one) the host's
//! record leaves nothing out of the build.
//!
//! The page names the session only for a live read. Each tool entry then
//! reports its own reachability and callability from the same observation.
//! Neither the saved revision nor a sibling tool proves either fact.
//! A change reaches the member when it builds from that choice. Saving it
//! revokes no grant and stops no call in flight (see
//! [`super::tool_overrides`]).

use meerkat_mob::{MobDefinition, ToolConfig};
use serde::{Deserialize, Serialize};

use super::digest::Sha256Digest;
use super::refusal::TOOLS_CHANGE_WORD;
use super::tool_overrides::{
    AgentToolOverrides, TOOL_CHOICES_NOT_TAKEN, TOOL_FAMILY_FEATURE_PREFIX,
    TOOL_FAMILY_GRANT_REQUIRED, TOOL_FAMILY_NOT_OFFERED_BY_HOST, TOOL_GIVEN_BY_PROFILE,
    TOOL_GRANT_REQUIRED, TOOL_OVERRIDES_BY_AN_AGENT, TOOL_OVERRIDES_OF_A_PLACED_AGENT, ToolFamily,
    ToolSwitch, host_offers, offers_enable, tool_not_addable,
};

/// The lock of a family every tool of which the profile's deny list names.
pub const LOCK_PROFILE_DENIES: &str = "profile_denies";
/// The lock of a mounted family of a profile that declares itself
/// read-only: a call is admitted only where its tool is read-only.
pub const LOCK_PROFILE_READ_ONLY: &str = "profile_read_only";
/// The grant the WorkGraph family comes with: the gateway's namespace
/// grant.
pub const GRANT_WORKGRAPH_NAMESPACE: &str = "workgraph_namespace";
/// The grant the mob family comes with: spawn authority over the mob's
/// profiles.
pub const GRANT_SPAWN_PROFILES: &str = "spawn_profiles";

/// What `meta/identity/tools` is asked: the tools of the agent `name`, or
/// of a profile alone (what a new agent of it would get). With both, the
/// agent is read as it would stand on `profile`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ReadTools {
    /// The agent.
    #[serde(default)]
    pub name: Option<String>,
    /// The profile, where no agent is named or the agent is read on
    /// another profile than its own.
    #[serde(default)]
    pub profile: Option<String>,
}

impl ReadTools {
    /// The read of the agent `name`.
    pub fn of_agent(name: impl Into<String>) -> Self {
        Self {
            name: Some(name.into()),
            profile: None,
        }
    }

    /// The read of the profile `profile` alone.
    pub fn of_profile(profile: impl Into<String>) -> Self {
        Self {
            name: None,
            profile: Some(profile.into()),
        }
    }
}

/// On, off, or not known: a preset, a resolved state, an active state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum UnitState {
    /// On.
    On,
    /// Off.
    Off,
    /// Not known: the fact has no source this read can ask.
    NotKnown,
}

impl UnitState {
    fn of(on: Option<bool>) -> Self {
        match on {
            Some(true) => Self::On,
            Some(false) => Self::Off,
            None => Self::NotKnown,
        }
    }
}

/// What an agent's record stores for one family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StoredSwitch {
    /// Nothing: the family follows the profile.
    Inherit,
    /// The agent mounts the family.
    Enable,
    /// The agent does not mount the family. A word of the answer's
    /// vocabulary that no read gives: no record stores it.
    Disable,
}

/// What the next build mounts of one unit, by the stored choice and the
/// profile. A host that records the tool surface of its members keeps, of
/// the native tools of a member it holds a record for, only the ones that
/// record names: there a build can have less than this says, and the
/// unit's active state tells what a build has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct UnitResolved {
    /// Whether the next build mounts it. `not_known` where the profile
    /// cannot be read here and the record stores nothing for the family.
    pub state: UnitState,
    /// What holds whatever the switch says; absent when nothing does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock: Option<&'static str>,
}

/// Where an active state was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ActiveSource {
    /// The member's session in this process, now.
    Live,
    /// The member's last recorded build: it is not materialized now.
    Recorded,
    /// Nowhere: no member, no session, or no build recorded.
    None,
}

/// What the agent's member has mounted of one unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct UnitActive {
    /// Whether it is mounted.
    pub state: UnitState,
    /// Where that was read.
    pub source: ActiveSource,
    /// The time of the recorded build, in milliseconds since the epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of_ms: Option<u64>,
}

/// Whether a unit can be called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum UsableState {
    /// A live member has it mounted and callable.
    Yes,
    /// It cannot be called.
    No,
    /// Not known.
    NotKnown,
}

/// Whether one unit can be used now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct UnitUsable {
    /// Whether it can be called.
    pub state: UsableState,
    /// Why not, where a reason is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Which switches a change may store for one unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct UnitSwitchable {
    /// Whether `enable` may be stored.
    pub enable: bool,
    /// Whether `disable` may be stored: `false` for every unit. No record
    /// takes a family away from what its profile gives.
    pub disable: bool,
    /// Why a switch may not be stored: the reason `enable` is refused for,
    /// or else the one `disable` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

/// The page's word for what no record can do: take a tool away from what
/// a profile gives ([`ToolsPage::removal`]).
pub const REMOVAL_NOT_SUPPORTED: &str = "not_supported";

/// The reason an entry is refused for where the caller may not change the
/// agent's tools at all and the refusal names no narrower reason.
pub const ENTRY_ACCESS_DENIED: &str = "access_denied";

/// Whether the caller may do one thing with one tool, and why not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct EntryAnswer {
    /// Whether the caller's save of it would be taken, as of this read.
    pub allowed: bool,
    /// Why not, where a reason is known: one of the read's reason tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

impl EntryAnswer {
    /// It would be taken.
    pub(crate) const fn yes() -> Self {
        Self {
            allowed: true,
            reason: None,
        }
    }

    /// It would not, for `reason`.
    pub(crate) const fn no(reason: Option<&'static str>) -> Self {
        Self {
            allowed: false,
            reason,
        }
    }
}

/// What an agent's record holds for one tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StoredEntry {
    /// The record adds the tool to what the profile gives.
    Add,
}

/// One tool of a family, as the read of an agent's tools answers it: what
/// the profile gives for it, what the agent's record holds for it, and
/// whether the caller may add it or hand it back. Each answer is the
/// save's own, asked before the save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ToolEntry {
    /// The tool's name: what a save writes in `tool_overrides.tools`.
    pub name: String,
    /// The tool's title, for a person: its name where it has no other.
    pub title: String,
    /// What the tool does, where it is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Whether the profile gives the tool: its family's switch there.
    pub profile: UnitState,
    /// What the agent's record holds for it. Absent where it holds
    /// nothing, and on a read of a profile alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stored: Option<StoredEntry>,
    /// Whether this tool is visible or deferred in the page's live session.
    /// Absent without a live observation, even for a recorded build.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<UnitActive>,
    /// Callability of this tool in that observation. Individual calls still
    /// pass through dispatch policy. Absent without a live observation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usable: Option<UnitUsable>,
    /// Whether the caller may add it.
    pub add: EntryAnswer,
    /// Whether the caller may hand an addition of it back. It speaks for
    /// the caller's right as of this read, also where nothing is stored.
    pub hand_back: EntryAnswer,
}

/// The entry reason a refusal of every change by the caller is said with:
/// the refusal's own feature where it is one of the read's reason tokens,
/// and [`ENTRY_ACCESS_DENIED`] otherwise.
pub(crate) fn entry_reason(refusal: &ToolsChangeRefusal) -> &'static str {
    [
        TOOL_CHOICES_NOT_TAKEN,
        TOOL_OVERRIDES_BY_AN_AGENT,
        TOOL_OVERRIDES_OF_A_PLACED_AGENT,
    ]
    .into_iter()
    .find(|token| refusal.feature.as_deref() == Some(*token))
    .unwrap_or(ENTRY_ACCESS_DENIED)
}

/// One unit of an agent's tools: a tool family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ToolUnit {
    /// The unit's kind: `family`.
    pub kind: &'static str,
    /// The family's token ([`ToolFamily::token`]).
    pub id: &'static str,
    /// The profile's switch for the family.
    pub preset: UnitState,
    /// What the agent's record stores. Absent on a read of a profile
    /// alone: nothing is stored for an agent that does not exist.
    #[serde(rename = "override", skip_serializing_if = "Option::is_none")]
    pub stored: Option<StoredSwitch>,
    /// What the next build mounts.
    pub resolved: UnitResolved,
    /// What the member has mounted now. Absent on a read of a profile
    /// alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<UnitActive>,
    /// Whether it can be used now. Absent on a read of a profile alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usable: Option<UnitUsable>,
    /// Which switches a change may store.
    pub switchable: UnitSwitchable,
    /// The grants the family comes with when it is mounted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<&'static str>,
    /// The family's tools the member has mounted: from `active` only.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// Every tool of the family, one entry each, also one the agent's
    /// record holds nothing for.
    pub entries: Vec<ToolEntry>,
}

/// Why the caller's change of an agent's tools would be refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ToolsChangeRefusal {
    /// The kind of the refusal the change would get: a kind of the
    /// family's refusals (`change_denied`, `owner_read_only`,
    /// `unsupported`), or a surface's own (`access_denied`, `read_only`,
    /// `candidate_launch`).
    pub kind: String,
    /// The feature an `unsupported` refusal names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    /// What a `change_denied` refusal names as denied: the token of a
    /// change class, or the word for a change of tools
    /// ([`TOOLS_CHANGE_WORD`]), which is no change class.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<&'static str>,
}

impl ToolsChangeRefusal {
    /// A refusal of `kind`.
    pub fn of(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            feature: None,
            change: None,
        }
    }

    /// An `unsupported` refusal that names `feature`.
    pub fn unsupported(feature: impl Into<String>) -> Self {
        Self {
            kind: "unsupported".to_owned(),
            feature: Some(feature.into()),
            change: None,
        }
    }

    /// The `change_denied` refusal of a change of tools: the host's rules
    /// for one do not give the caller the change.
    pub fn change_denied() -> Self {
        Self {
            kind: "change_denied".to_owned(),
            feature: None,
            change: Some(TOOLS_CHANGE_WORD),
        }
    }

    /// The `access_denied` refusal: the caller's surface gives it no right
    /// to change this agent's tools.
    pub(crate) fn access_denied() -> Self {
        Self::of("access_denied")
    }
}

/// Whether the caller may change the tools the read answers. It writes
/// `can_change`, and `change_refusal` beside a `false`: the two are one
/// fact, so no answer carries a refusal beside `true` or none beside
/// `false`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ToolsChange {
    /// A change by the caller would be judged on its content.
    Allowed,
    /// A change by the caller would be judged on its content, and the
    /// host's rules would hold it for a person's decision. It writes
    /// `can_change: true`, as [`Self::Allowed`] does: a surface that does
    /// not hold such a change for its caller says so in its place
    /// ([`ToolsPage::refuse_change`]).
    Held,
    /// A change by the caller is refused whatever it stores.
    Refused(ToolsChangeRefusal),
}

impl Serialize for ToolsChange {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Wire<'a> {
            can_change: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            change_refusal: Option<&'a ToolsChangeRefusal>,
        }
        let wire = match self {
            Self::Allowed | Self::Held => Wire {
                can_change: true,
                change_refusal: None,
            },
            Self::Refused(refusal) => Wire {
                can_change: false,
                change_refusal: Some(refusal),
            },
        };
        wire.serialize(serializer)
    }
}

/// The answer of `meta/identity/tools`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ToolsPage {
    /// The profile the units were read on.
    pub profile: String,
    /// The digest of the agent's row, which covers its overrides: the one
    /// an update of the agent names as `expected_spec_digest`. Absent on a
    /// read of a profile alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec_digest: Option<Sha256Digest>,
    /// The revision of the agent's row, when its record counts one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec_revision: Option<u64>,
    /// The session that answered the live read. The digest and revision
    /// identify the stored row, independently of what this session reports.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<meerkat_core::SessionId>,
    /// Whether the caller may change these tools.
    #[serde(flatten)]
    pub change: ToolsChange,
    /// Whether somebody can be given a tool to add here: `false` on a
    /// Console whose host lists no administrator, where nobody can add a
    /// tool until it does.
    pub access_configured: bool,
    /// Whether a record can take a tool away from what a profile gives:
    /// [`REMOVAL_NOT_SUPPORTED`], for every agent.
    pub removal: &'static str,
    /// The units, in the order a profile's tool configuration lists its
    /// switches.
    pub units: Vec<ToolUnit>,
}

impl ToolsPage {
    /// The page with a change by the caller refused as `refusal`: what the
    /// surface the call arrived on refuses before the family is asked
    /// stands before what the family would refuse.
    pub fn refuse_change(&mut self, refusal: ToolsChangeRefusal) {
        self.change = ToolsChange::Refused(refusal);
    }

    /// The page with every tool's addition and handing back refused for
    /// `reason`: the caller changes none of these tools, so `reason`
    /// stands on every entry, in place of a reason the family's own rules
    /// gave for one tool (a grant the caller lacks, a family without a
    /// table, a tool the profile gives) and of the bare no of a tool the
    /// record holds. A caller refused as a whole can do nothing about any
    /// single tool, and the read says the one thing it can act on.
    pub fn refuse_entries(&mut self, reason: &'static str) {
        for entry in self.units.iter_mut().flat_map(|unit| &mut unit.entries) {
            entry.add = EntryAnswer::no(Some(reason));
            entry.hand_back = EntryAnswer::no(Some(reason));
        }
    }

    /// The page with no family's enable offered, for `reason`: the caller
    /// adds single tools alone, and a whole family is given by another
    /// caller (an administrator of the surface's access configuration, or
    /// the host's own). A unit whose enable was offered names `reason`; a
    /// unit whose enable was refused already keeps its own reason. Nothing
    /// else of a unit is changed, its tools' entries least of all: what
    /// the caller adds and hands back by name stays as it was answered.
    pub(crate) fn refuse_family_enables(&mut self, reason: &'static str) {
        for unit in &mut self.units {
            if unit.switchable.enable {
                unit.switchable.enable = false;
                unit.switchable.reason = Some(reason);
            }
        }
    }

    /// The page with each addition the caller's rules do not give refused
    /// ([`TOOL_GRANT_REQUIRED`]): `gives` answers whether a rule of the
    /// caller lists the tool. Handing back asks no unit.
    pub(crate) fn bound_additions(&mut self, gives: impl Fn(&str) -> bool) {
        for entry in self.units.iter_mut().flat_map(|unit| &mut unit.entries) {
            if entry.add.allowed && !gives(&entry.name) {
                entry.add = EntryAnswer::no(Some(TOOL_GRANT_REQUIRED));
            }
        }
    }
}

/// Whether a live member's tool can be called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveCallable {
    /// It can.
    Yes,
    /// It cannot, for this reason (the runtime's token).
    No(String),
    /// The session's service does not say.
    NotKnown,
}

/// One tool of a live member's session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTool {
    /// Its name.
    pub name: String,
    /// Whether the model can reach it: its next request carries the tool
    /// or lists it in the deferred catalog.
    pub reached: bool,
    /// Whether it can be called.
    pub callable: LiveCallable,
}

/// What an agent's member has mounted, as the identity runtime reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mounted {
    /// The tools of its session in this process.
    Live(Vec<LiveTool>),
    /// The tools of its last recorded build, published at `as_of_ms`: the
    /// member is not materialized now.
    Recorded {
        /// The tool names.
        names: Vec<String>,
        /// When the build was recorded.
        as_of_ms: u64,
    },
    /// Nothing is known: no member, no session, or no build recorded.
    None,
}

/// What a read of tool units is computed from.
#[derive(Clone, Copy)]
pub(crate) struct UnitFacts<'a> {
    /// The profile's tool configuration; `None` for a profile that cannot
    /// be read here (one bound by reference to a realm profile).
    pub(crate) profile: Option<&'a ToolConfig>,
    /// The mob's current definition: it bounds what a build takes of
    /// the agent's stored enables, and says whether a family is offered
    /// to one ([`host_offers`]).
    pub(crate) definition: &'a MobDefinition,
    /// Whether the launch's answer on agent memory for the profile is a
    /// bound (the host said no, or the profile is bound by reference with
    /// no answer): a memory enable is then not offered
    /// ([`offers_enable`]).
    pub(crate) memory_bound: bool,
    /// The agent's stored overrides; `None` on a read of a profile alone.
    pub(crate) overrides: Option<&'a AgentToolOverrides>,
    /// What the agent's member has mounted; `None` on a read of a profile
    /// alone.
    pub(crate) mounted: Option<&'a Mounted>,
    /// The seated member's profile, independent of any previewed profile.
    pub(crate) live_profile: Option<&'a ToolConfig>,
}

/// The tool names by which a family is recognized among a member's
/// mounted tools: the names the family's switch brings in the build that
/// composes it ([`meerkat::tool_family_switch_names`]), so a tool a build
/// mounts outside the switch (`memory_handover`, with the compactor) is no
/// name of the memory family here and does not make it read as on.
/// The built-in tools are the task and utility tools; the mob family is
/// the agent mob tools.
pub(crate) fn family_tool_names(family: ToolFamily) -> Vec<&'static str> {
    let of = |names: &[&str]| -> Vec<&'static str> {
        names
            .iter()
            .filter_map(|name| meerkat::tool_family_switch_names(name))
            .flatten()
            .collect()
    };
    match family {
        ToolFamily::Builtins => of(&["tasks", "utility"]),
        ToolFamily::Mob => meerkat_mob::AGENT_MOB_TOOL_NAMES.to_vec(),
        _ => of(&[family.token()]),
    }
}

/// The tool names a unit's `tools` can list for a family: every name of
/// the family's table in the build that composes it
/// ([`meerkat::tool_family_names`]), the switch's names
/// ([`family_tool_names`]) and any tool a build mounts outside the switch.
fn family_listed_names(family: ToolFamily) -> Vec<&'static str> {
    match family {
        ToolFamily::Builtins | ToolFamily::Mob => family_tool_names(family),
        _ => meerkat::tool_family_names(family.token()).unwrap_or_default(),
    }
}

/// The reason a feature of a family's switch is named by.
fn reason_of(feature: &'static str) -> &'static str {
    feature
        .strip_prefix(TOOL_FAMILY_FEATURE_PREFIX)
        .unwrap_or(feature)
}

/// `units` as a launch whose gate on tool choices is closed answers them
/// ([`meerkat_mob::IdentityToolChoiceGate`]): no unit takes an enable, and
/// none takes a disable. A unit whose enable was refused already keeps its
/// own reason. One whose enable was offered names the gate's
/// ([`TOOL_CHOICES_NOT_TAKEN`]), in place of the reason its disable had: a
/// unit has one reason, its enable's first. Nothing else of a unit is
/// changed.
pub(crate) fn without_choices(units: &mut [ToolUnit]) {
    for unit in units {
        if unit.switchable.enable {
            unit.switchable.enable = false;
            unit.switchable.reason = Some(TOOL_CHOICES_NOT_TAKEN);
        }
        unit.switchable.disable = false;
    }
}

/// The units of `facts`: every family, in [`ToolFamily::ALL`]'s order.
pub(crate) fn family_units(facts: UnitFacts<'_>) -> Vec<ToolUnit> {
    // What a build of the agent runs on: its profile's tool configuration
    // under its overrides as the mob's current definition bounds them, by
    // the build's own rule. A build and this read resolve by one function,
    // so they cannot differ.
    let resolved = facts.profile.map(|tools| match facts.overrides {
        Some(overrides) => overrides.to_core().resolve_tools(tools, facts.definition),
        None => tools.clone(),
    });
    ToolFamily::ALL
        .into_iter()
        .map(|family| family_unit(family, facts, resolved.as_ref()))
        .collect()
}

/// A family is reachable if any of its tools is, and callable if at least
/// one reachable tool is callable. The same rule for a single name gives
/// the entry's answer. A profile can restrict a call, never prove one.
fn live_status(
    family: ToolFamily,
    profile: Option<&ToolConfig>,
    live: &[LiveTool],
    names: &[&str],
    lock: Option<&str>,
) -> (UnitActive, UnitUsable) {
    let matches = || {
        live.iter()
            .filter(|tool| names.contains(&tool.name.as_str()))
    };
    let reached = || matches().filter(|tool| tool.reached);
    let allowed =
        || reached().filter(|tool| profile.is_none_or(|tools| !tools.deny.contains(&tool.name)));
    let active = UnitActive {
        state: UnitState::of((!names.is_empty()).then(|| reached().next().is_some())),
        source: ActiveSource::Live,
        as_of_ms: None,
    };
    let unavailable = |tool: &LiveTool| match &tool.callable {
        LiveCallable::No(reason) => Some(reason.clone()),
        _ => None,
    };
    let (state, reason) = if names.is_empty() {
        (UsableState::NotKnown, None)
    } else if active.state == UnitState::Off {
        (
            UsableState::No,
            matches()
                .find_map(unavailable)
                .or_else(|| lock.map(str::to_owned)),
        )
    } else if allowed().next().is_none() {
        (UsableState::No, Some(LOCK_PROFILE_DENIES.to_owned()))
    } else if profile.is_some_and(|tools| tools.read_only) {
        // Read-only is enforced per call. Shell tools cannot meet it and
        // the catalog does not report mutation classes for other tools.
        let state = if family == ToolFamily::Shell {
            UsableState::No
        } else {
            UsableState::NotKnown
        };
        (state, Some(LOCK_PROFILE_READ_ONLY.to_owned()))
    } else if allowed().any(|tool| tool.callable == LiveCallable::Yes) {
        (UsableState::Yes, None)
    } else if allowed().any(|tool| tool.callable == LiveCallable::NotKnown) {
        (UsableState::NotKnown, None)
    } else {
        (UsableState::No, allowed().find_map(unavailable))
    };
    (active, UnitUsable { state, reason })
}

fn family_unit(
    family: ToolFamily,
    facts: UnitFacts<'_>,
    resolved: Option<&ToolConfig>,
) -> ToolUnit {
    let vocabulary = family_tool_names(family);
    // What the unit's `tools` lists: the live names of the family's whole
    // table, which holds a tool a build mounts outside the family's switch
    // (`memory_handover`). The unit is JUDGED by the switch's names above:
    // such a tool can be listed while the unit reads off.
    let listed = family_listed_names(family);
    let offered =
        family == ToolFamily::Comms || offers_enable(facts.definition, facts.memory_bound, family);
    // Gated at the next build.
    let gated = resolved.is_some_and(|tools| family.grant_gated(tools));
    let switch = facts
        .overrides
        .and_then(|overrides| overrides.switch_of(family));
    let preset = facts.profile.map(|tools| family.preset(tools));
    // What the next build mounts: no member is built without comms;
    // otherwise what the resolved configuration switches on (a stored
    // enable the mob's definition does not offer is not in it), and a
    // family of its gate, which a build mounts closed whatever its switch
    // says and whatever the definition offers to an enable. Where the
    // profile cannot be read, only what the row itself stores is known:
    // a stored enable is mounted where the mob's DEFINITION offers the
    // family, which is what the build's rule goes by. The launch's bound
    // on agent memory is no bound on that build, so it is not asked here.
    let mounts = if family == ToolFamily::Comms {
        Some(true)
    } else {
        match resolved {
            Some(tools) => Some(family.preset(tools) || family.grant_gated(tools)),
            None => switch.map(|switch| {
                switch == ToolSwitch::Enable && host_offers(facts.definition, family)
            }),
        }
    };
    let denied = |name: &str| {
        facts
            .profile
            .is_some_and(|tools| tools.deny.iter().any(|denied| denied == name))
    };
    let read_only = facts.profile.is_some_and(|tools| tools.read_only);
    // A family the next build mounts is locked by what closes it there:
    // the gate, the deny list, the read-only flag. A family it is KNOWN
    // not to mount, and that is not offered to an agent's enable, says
    // that: no enable of the agent's mounts it. Where what the build
    // mounts is not known, no lock is given.
    let lock = if mounts == Some(true) {
        if gated {
            Some(reason_of(TOOL_FAMILY_GRANT_REQUIRED))
        } else if !vocabulary.is_empty() && vocabulary.iter().all(|name| denied(name)) {
            Some(LOCK_PROFILE_DENIES)
        } else if read_only {
            Some(LOCK_PROFILE_READ_ONLY)
        } else {
            None
        }
    } else if mounts == Some(false) && !offered {
        Some(reason_of(TOOL_FAMILY_NOT_OFFERED_BY_HOST))
    } else {
        None
    };
    let refusal = |switch| family.not_switchable_on(switch, facts.profile, offered);
    let (enable, disable) = (refusal(ToolSwitch::Enable), refusal(ToolSwitch::Disable));
    // A member that is not live can use nothing now: what is off or locked
    // at its next build is not usable then either, and the rest is not
    // known until a build.
    let not_live = || match (mounts, lock) {
        (Some(false), _) | (_, Some(_)) => UnitUsable {
            state: UsableState::No,
            reason: lock.map(str::to_owned),
        },
        _ => UnitUsable {
            state: UsableState::NotKnown,
            reason: None,
        },
    };
    let mut tools = Vec::new();
    let (active, usable) = match facts.mounted {
        None => (None, None),
        Some(Mounted::None) => (
            Some(UnitActive {
                state: UnitState::NotKnown,
                source: ActiveSource::None,
                as_of_ms: None,
            }),
            Some(not_live()),
        ),
        Some(Mounted::Recorded { names, as_of_ms }) => {
            tools = names
                .iter()
                .filter(|name| listed.contains(&name.as_str()))
                .cloned()
                .collect();
            let of_the_switch = names.iter().any(|name| vocabulary.contains(&name.as_str()));
            (
                Some(UnitActive {
                    state: UnitState::of((!vocabulary.is_empty()).then_some(of_the_switch)),
                    source: ActiveSource::Recorded,
                    as_of_ms: Some(*as_of_ms),
                }),
                Some(not_live()),
            )
        }
        Some(Mounted::Live(live)) => {
            tools = live
                .iter()
                .filter(|tool| tool.reached && listed.contains(&tool.name.as_str()))
                .map(|tool| tool.name.clone())
                .collect();
            let (active, usable) = live_status(
                family,
                facts.live_profile,
                live,
                &vocabulary,
                lock.filter(|_| facts.live_profile == facts.profile),
            );
            (Some(active), Some(usable))
        }
    };
    // Every tool of the family, with the answers a save of it would get
    // from the family's own rules: a tool the record holds, or has through
    // its own enable of the family, is not added again; one the profile
    // gives restates it and would be left out; one of a family that has no
    // table is no tool a record may hold.
    let adds = facts.overrides.map(AgentToolOverrides::tools);
    let entries = vocabulary
        .into_iter()
        .map(|name| {
            let stored = adds.is_some_and(|adds| adds.contains(name));
            let add = if stored || switch == Some(ToolSwitch::Enable) {
                EntryAnswer::no(None)
            } else if preset == Some(true) {
                EntryAnswer::no(Some(TOOL_GIVEN_BY_PROFILE))
            } else if let Some(feature) = tool_not_addable(name) {
                EntryAnswer::no(Some(feature))
            } else {
                EntryAnswer::yes()
            };
            let (active, usable) = match facts.mounted {
                Some(Mounted::Live(live)) => {
                    let (active, usable) =
                        live_status(family, facts.live_profile, live, &[name], None);
                    (Some(active), Some(usable))
                }
                _ => (None, None),
            };
            ToolEntry {
                active,
                usable,
                name: name.to_owned(),
                title: name.to_owned(),
                description: match family {
                    ToolFamily::Builtins => {
                        meerkat_tools::builtin::task_or_utility_description(name).map(str::to_owned)
                    }
                    _ => None,
                },
                profile: UnitState::of(preset),
                stored: stored.then_some(StoredEntry::Add),
                add,
                hand_back: EntryAnswer::yes(),
            }
        })
        .collect();
    ToolUnit {
        kind: "family",
        id: family.token(),
        preset: UnitState::of(preset),
        stored: facts.overrides.map(|_| match switch {
            Some(ToolSwitch::Enable) => StoredSwitch::Enable,
            Some(ToolSwitch::Disable) => StoredSwitch::Disable,
            None => StoredSwitch::Inherit,
        }),
        resolved: UnitResolved {
            state: UnitState::of(mounts),
            lock,
        },
        active,
        usable,
        switchable: UnitSwitchable {
            enable: enable.is_none(),
            disable: disable.is_none(),
            reason: enable.or(disable).map(reason_of),
        },
        grants: match family {
            ToolFamily::Workgraph => vec![GRANT_WORKGRAPH_NAMESPACE],
            ToolFamily::Mob => vec![GRANT_SPAWN_PROFILES],
            _ => Vec::new(),
        },
        tools,
        entries,
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn overrides(families: Value) -> AgentToolOverrides {
        serde_json::from_value(json!({ "families": families })).expect("overrides")
    }

    /// A mob whose profile `worker` has `profile` as its tool
    /// configuration, beside a profile `full` that has the shell, image
    /// generation and WorkGraph on where `everything` says so: the three
    /// families a definition offers to an agent's enable only while a
    /// profile of it uses them.
    fn mob_of(profile: &ToolConfig, everything: bool) -> MobDefinition {
        let mut definition = serde_json::to_value(
            MobDefinition::from_toml(&format!(
                "[mob]\nid = \"units\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\n\
                 [profiles.worker.tools]\ncomms = true\n\n\
                 [profiles.full]\nmodel = \"gpt-5.5\"\n\n\
                 [profiles.full.tools]\ncomms = true\nshell = {everything}\n\
                 image_generation = {everything}\nworkgraph = {everything}\n"
            ))
            .expect("a definition"),
        )
        .expect("the definition as JSON");
        definition["profiles"]["worker"]["tools"] =
            serde_json::to_value(profile).expect("the tool configuration as JSON");
        serde_json::from_value(definition).expect("the definition with the profile's tools")
    }

    /// [`mob_of`] where every family is offered to an agent's enable.
    fn offering_everything(profile: &ToolConfig) -> MobDefinition {
        mob_of(profile, true)
    }

    /// The units of an agent of `profile` with `stored` overrides whose
    /// member has `mounted`, as JSON keyed by the family's token, in a mob
    /// that offers every family.
    fn agent_units(profile: &ToolConfig, stored: &AgentToolOverrides, mounted: &Mounted) -> Value {
        keyed(family_units(UnitFacts {
            profile: Some(profile),
            definition: &offering_everything(profile),
            memory_bound: false,
            overrides: Some(stored),
            mounted: Some(mounted),
            live_profile: Some(profile),
        }))
    }

    fn keyed(units: Vec<ToolUnit>) -> Value {
        Value::Object(
            units
                .into_iter()
                .map(|unit| {
                    (
                        unit.id.to_owned(),
                        serde_json::to_value(unit).expect("unit"),
                    )
                })
                .collect(),
        )
    }

    fn live(name: &str) -> LiveTool {
        LiveTool {
            name: name.to_owned(),
            reached: true,
            callable: LiveCallable::Yes,
        }
    }

    fn comms_profile() -> ToolConfig {
        ToolConfig {
            comms: true,
            ..ToolConfig::default()
        }
    }

    /// Whether a unit reads "on": mounted in a live member and usable.
    fn is_on(unit: &Value) -> bool {
        unit["active"]["state"] == "on"
            && unit["active"]["source"] == "live"
            && unit["usable"]["state"] == "yes"
    }

    /// A read of a profile alone answers every family once, in the order a
    /// profile lists its switches, with the profile's switch as the preset
    /// and as what a new agent's first build mounts. It states no override,
    /// no active state and no use: there is no agent. No member is written
    /// as null.
    #[test]
    fn a_profile_alone_answers_every_family_with_its_preset_and_no_agent_state() {
        let profile = ToolConfig {
            comms: true,
            memory: true,
            ..ToolConfig::default()
        };
        let units = family_units(UnitFacts {
            profile: Some(&profile),
            definition: &offering_everything(&profile),
            memory_bound: false,
            overrides: None,
            mounted: None,
            live_profile: None,
        });
        let ids: Vec<&str> = units.iter().map(|unit| unit.id).collect();
        assert_eq!(
            ids,
            [
                "builtins",
                "shell",
                "comms",
                "memory",
                "workgraph",
                "mob",
                "schedule",
                "image_generation",
            ]
        );
        let units = keyed(units);
        // A unit lists every tool of its family as an entry. The memory
        // family, which the profile gives, has one tool: there is nothing
        // to add, and no record to say what is stored.
        assert_eq!(
            units["memory"],
            json!({
                "kind": "family",
                "id": "memory",
                "preset": "on",
                "resolved": { "state": "on" },
                "switchable": {
                    "enable": true,
                    "disable": false,
                    "reason": "not_removed_per_agent",
                },
                "entries": [{
                    "name": "memory_search",
                    "title": "memory_search",
                    "profile": "on",
                    "add": { "allowed": false, "reason": "tool_given_by_profile" },
                    "hand_back": { "allowed": true },
                }],
            })
        );
        // The shell, which the profile does not give, is a family whose
        // tools are not added one by one: each of its tools says so.
        let shell_tools = family_tool_names(ToolFamily::Shell);
        assert!(!shell_tools.is_empty(), "the shell family has tools");
        let shell_entries: Vec<Value> = shell_tools
            .iter()
            .map(|name| {
                json!({
                    "name": name,
                    "title": name,
                    "profile": "off",
                    "add": { "allowed": false, "reason": "tool_family_has_no_table" },
                    "hand_back": { "allowed": true },
                })
            })
            .collect();
        assert_eq!(
            units["shell"],
            json!({
                "kind": "family",
                "id": "shell",
                "preset": "off",
                "resolved": { "state": "off" },
                "switchable": {
                    "enable": true,
                    "disable": false,
                    "reason": "not_removed_per_agent",
                },
                "entries": shell_entries,
            })
        );
        assert!(!units.to_string().contains("null"), "{units:#}");
    }

    /// The families that are not plain switches say so with a reason, and
    /// name the grant they come with: comms is always on and has no
    /// switch; the mob and WorkGraph families cannot be switched on. No
    /// family can be switched off: every unit answers its disable as not
    /// storable, and a family whose enable is storable names the disable's
    /// reason.
    #[test]
    fn the_families_that_are_no_plain_switch_say_why_and_name_their_grant() {
        let units = keyed(family_units(UnitFacts {
            profile: Some(&comms_profile()),
            definition: &offering_everything(&comms_profile()),
            memory_bound: false,
            overrides: None,
            mounted: None,
            live_profile: None,
        }));
        assert_eq!(
            units["comms"]["switchable"],
            json!({ "enable": false, "disable": false, "reason": "always_on" })
        );
        assert_eq!(units["comms"]["resolved"], json!({ "state": "on" }));
        for (family, grant) in [
            ("workgraph", "workgraph_namespace"),
            ("mob", "spawn_profiles"),
        ] {
            assert_eq!(
                units[family]["switchable"],
                json!({ "enable": false, "disable": false, "reason": "grants_authority" }),
                "{family}"
            );
            assert_eq!(units[family]["grants"], json!([grant]), "{family}");
        }
        for family in [
            "builtins",
            "shell",
            "memory",
            "schedule",
            "image_generation",
        ] {
            assert!(units[family].get("grants").is_none(), "{family}");
            assert_eq!(
                units[family]["switchable"],
                json!({ "enable": true, "disable": false, "reason": "not_removed_per_agent" }),
                "{family}"
            );
        }
        // The read's reasons are the write's features without their
        // prefix, so the two cannot name one refusal two ways: the reason
        // an enable is refused for, or else the one a disable is. A disable
        // is refused for every family, so every unit names a reason.
        for family in ToolFamily::ALL {
            let disable = family
                .not_switchable(ToolSwitch::Disable)
                .expect("a disable is stored for no family");
            assert_eq!(
                disable,
                crate::identity_creation::TOOL_FAMILY_NOT_REMOVED_PER_AGENT
            );
            let feature = family.not_switchable(ToolSwitch::Enable).unwrap_or(disable);
            assert_eq!(
                units[family.token()]["switchable"]["reason"],
                json!(feature.strip_prefix("tool_family_").expect("the prefix")),
                "{feature}"
            );
            assert_eq!(
                units[family.token()]["switchable"]["disable"],
                json!(false),
                "{family:?}"
            );
        }
    }

    /// An override wins over the profile's switch in what the next build
    /// mounts, and the stored word is said beside it. A stored enable is
    /// not "on": an agent whose member is not live has nothing mounted, and
    /// its units say not known or no, never yes.
    #[test]
    fn a_stored_override_resolves_and_is_never_on_by_itself() {
        let profile = ToolConfig {
            comms: true,
            memory: true,
            ..ToolConfig::default()
        };
        let stored = overrides(json!({ "shell": "enable" }));
        for mounted in [
            Mounted::None,
            Mounted::Recorded {
                names: vec!["shell".to_owned(), "memory_search".to_owned()],
                as_of_ms: 1_700_000_000_000,
            },
        ] {
            let units = agent_units(&profile, &stored, &mounted);
            assert_eq!(units["shell"]["override"], "enable");
            assert_eq!(units["shell"]["resolved"], json!({ "state": "on" }));
            assert_eq!(units["memory"]["override"], "inherit");
            assert_eq!(units["memory"]["resolved"], json!({ "state": "on" }));
            assert_eq!(units["schedule"]["override"], "inherit");
            assert_eq!(units["schedule"]["resolved"], json!({ "state": "off" }));
            for (family, unit) in units.as_object().expect("units") {
                assert!(!is_on(unit), "{family}: {unit:#}");
                assert_ne!(unit["usable"]["state"], "yes", "{family}: {unit:#}");
            }
            // What the next build leaves out cannot be used then; what it
            // mounts is not known to be usable until it is built.
            assert_eq!(units["schedule"]["usable"], json!({ "state": "no" }));
            assert_eq!(units["shell"]["usable"], json!({ "state": "not_known" }));
        }
        let never_built = agent_units(&profile, &stored, &Mounted::None);
        assert_eq!(
            never_built["shell"]["active"],
            json!({ "state": "not_known", "source": "none" })
        );
        let recorded = agent_units(
            &profile,
            &stored,
            &Mounted::Recorded {
                names: vec!["memory_search".to_owned(), "send_message".to_owned()],
                as_of_ms: 1_700_000_000_000,
            },
        );
        // The recorded build had memory and no shell: the record says what
        // it had and when, and the row's override says what comes next.
        assert_eq!(
            recorded["memory"]["active"],
            json!({ "state": "on", "source": "recorded", "as_of_ms": 1_700_000_000_000_u64 })
        );
        assert_eq!(recorded["memory"]["tools"], json!(["memory_search"]));
        assert_eq!(
            recorded["shell"]["active"],
            json!({ "state": "off", "source": "recorded", "as_of_ms": 1_700_000_000_000_u64 })
        );
        assert!(recorded["shell"].get("tools").is_none());
    }

    /// "On" comes only from a live member that has the family mounted and
    /// callable. A live member that lacks a family the row now enables
    /// reads off (until its next build), a mounted family whose tools
    /// cannot be called reads not usable with the runtime's reason, and a
    /// tool the model cannot reach is not mounted for it.
    #[test]
    fn on_is_only_a_live_members_mounted_and_callable_family() {
        let profile = comms_profile();
        let stored = overrides(json!({ "shell": "enable", "schedule": "enable" }));
        let schedule_tool = family_tool_names(ToolFamily::Schedule)
            .first()
            .copied()
            .expect("the schedule family has tools");
        let mounted = Mounted::Live(vec![
            live("send_message"),
            LiveTool {
                name: schedule_tool.to_owned(),
                reached: true,
                callable: LiveCallable::No("temporarily_unavailable".to_owned()),
            },
            LiveTool {
                name: "memory_search".to_owned(),
                reached: false,
                callable: LiveCallable::Yes,
            },
        ]);
        let units = agent_units(&profile, &stored, &mounted);
        assert!(is_on(&units["comms"]), "{:#}", units["comms"]);
        assert_eq!(units["comms"]["tools"], json!(["send_message"]));
        // Enabled in the row, not in the live member: off now, on at the
        // next build.
        assert_eq!(units["shell"]["resolved"], json!({ "state": "on" }));
        assert_eq!(
            units["shell"]["active"],
            json!({ "state": "off", "source": "live" })
        );
        assert_eq!(units["shell"]["usable"], json!({ "state": "no" }));
        assert_eq!(
            units["schedule"]["active"],
            json!({ "state": "on", "source": "live" })
        );
        assert_eq!(
            units["schedule"]["usable"],
            json!({ "state": "no", "reason": "temporarily_unavailable" })
        );
        assert_eq!(
            units["memory"]["active"],
            json!({ "state": "off", "source": "live" })
        );
        let on: Vec<&String> = units
            .as_object()
            .expect("units")
            .iter()
            .filter_map(|(family, unit)| is_on(unit).then_some(family))
            .collect();
        assert_eq!(on, ["comms"]);
        // A service that does not say whether a tool can be called leaves
        // the use not known: never yes.
        let unsaid = agent_units(
            &profile,
            &stored,
            &Mounted::Live(vec![LiveTool {
                name: "send_message".to_owned(),
                reached: true,
                callable: LiveCallable::NotKnown,
            }]),
        );
        assert_eq!(unsaid["comms"]["usable"], json!({ "state": "not_known" }));
        let send = unsaid["comms"]["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .find(|entry| entry["name"] == "send_message")
            .expect("send_message");
        assert_eq!(send["active"], json!({"state":"on", "source":"live"}));
        assert_eq!(send["usable"], json!({"state":"not_known"}));
    }

    #[test]
    fn saved_and_live_entries_are_independent_even_within_one_family() {
        let saved = AgentToolOverrides::default().with_tools(["datetime"]);
        let recorded = Mounted::Recorded {
            names: vec!["datetime".to_owned()],
            as_of_ms: 10,
        };
        for mounted in [Mounted::None, recorded] {
            let units = agent_units(&comms_profile(), &saved, &mounted);
            for entry in units["builtins"]["entries"].as_array().expect("entries") {
                assert!(entry.get("active").is_none() && entry.get("usable").is_none());
            }
        }
        let mounted = Mounted::Live(vec![
            live("blob_inspect"),
            LiveTool {
                name: "datetime".to_owned(),
                reached: false,
                callable: LiveCallable::Yes,
            },
            LiveTool {
                name: "apply_patch".to_owned(),
                reached: true,
                callable: LiveCallable::No("temporarily_unavailable".to_owned()),
            },
        ]);
        let units = agent_units(&comms_profile(), &saved, &mounted);
        let family = &units["builtins"];
        let entry = |name: &str| {
            family["entries"]
                .as_array()
                .expect("entries")
                .iter()
                .find(|entry| entry["name"] == name)
                .expect("entry")
        };
        assert!(is_on(family));
        assert!(is_on(entry("blob_inspect")));
        assert!(entry("blob_inspect").get("stored").is_none());
        let hidden = entry("datetime");
        assert_eq!(hidden["stored"], "add");
        assert_eq!(hidden["active"], json!({"state":"off", "source":"live"}));
        assert_eq!(hidden["usable"], json!({"state":"no"}));
        let unavailable = entry("apply_patch");
        assert_eq!(
            unavailable["active"],
            json!({"state":"on", "source":"live"})
        );
        assert_eq!(
            unavailable["usable"],
            json!({"state":"no", "reason":"temporarily_unavailable"})
        );
    }

    #[test]
    fn a_preview_cannot_lift_the_live_members_read_only_restriction() {
        let read_only = ToolConfig {
            read_only: true,
            ..comms_profile()
        };
        let preview = comms_profile();
        let mounted = Mounted::Live(vec![live("datetime")]);
        let units = keyed(family_units(UnitFacts {
            profile: Some(&preview),
            definition: &offering_everything(&preview),
            memory_bound: false,
            overrides: Some(&AgentToolOverrides::default()),
            mounted: Some(&mounted),
            live_profile: Some(&read_only),
        }));
        let family = &units["builtins"];
        let entry = family["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .find(|entry| entry["name"] == "datetime")
            .expect("datetime");
        assert_eq!(entry["active"], json!({"state":"on", "source":"live"}));
        assert_eq!(
            entry["usable"],
            json!({"state":"not_known", "reason":"profile_read_only"})
        );
        assert_eq!(family["usable"], entry["usable"]);
    }

    /// The profile's locks hold whatever the row enables, and each is
    /// named: a family every tool of which the profile denies, a read-only
    /// profile, and a family of the profile's tool grant gate, which is
    /// mounted closed until a grant opens it: an enable opens nothing and
    /// is not offered.
    #[test]
    fn the_profiles_locks_are_named_and_no_override_lifts_them() {
        let shell_tools: Vec<String> = family_tool_names(ToolFamily::Shell)
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert!(!shell_tools.is_empty());
        let denies_shell = ToolConfig {
            comms: true,
            shell: true,
            deny: shell_tools.clone(),
            ..ToolConfig::default()
        };
        let live_shell = Mounted::Live(shell_tools.iter().map(|name| live(name)).collect());
        let units = agent_units(&denies_shell, &AgentToolOverrides::default(), &live_shell);
        assert_eq!(
            units["shell"]["resolved"],
            json!({ "state": "on", "lock": "profile_denies" })
        );
        assert_eq!(
            units["shell"]["usable"],
            json!({ "state": "no", "reason": "profile_denies" })
        );
        assert!(!is_on(&units["shell"]));
        // One denied tool of several locks nothing: the family is used by
        // its other tools.
        let denies_one = ToolConfig {
            deny: shell_tools[..1].to_vec(),
            ..denies_shell
        };
        let units = agent_units(&denies_one, &AgentToolOverrides::default(), &live_shell);
        assert_eq!(units["shell"]["resolved"], json!({ "state": "on" }));
        assert!(is_on(&units["shell"]));

        let read_only = ToolConfig {
            comms: true,
            shell: true,
            memory: true,
            read_only: true,
            ..ToolConfig::default()
        };
        let mounted = Mounted::Live(vec![live(&shell_tools[0]), live("memory_search")]);
        let units = agent_units(&read_only, &AgentToolOverrides::default(), &mounted);
        for family in ["shell", "memory", "comms"] {
            assert_eq!(
                units[family]["resolved"],
                json!({ "state": "on", "lock": "profile_read_only" }),
                "{family}"
            );
            assert!(!is_on(&units[family]), "{family}");
        }
        assert_eq!(
            units["shell"]["usable"],
            json!({ "state": "no", "reason": "profile_read_only" })
        );
        assert_eq!(
            units["memory"]["usable"],
            json!({ "state": "not_known", "reason": "profile_read_only" })
        );

        let gated = ToolConfig {
            comms: true,
            grant_gated: meerkat_core::tool_grant::GrantGatedTools::default().with_family("shell"),
            ..ToolConfig::default()
        };
        // Closed by the gate: mounted, hidden from the model.
        let closed = Mounted::Live(vec![LiveTool {
            name: shell_tools[0].clone(),
            reached: false,
            callable: LiveCallable::Yes,
        }]);
        let units = agent_units(&gated, &AgentToolOverrides::default(), &closed);
        assert_eq!(
            units["shell"]["resolved"],
            json!({ "state": "on", "lock": "grant_required" })
        );
        assert_eq!(
            units["shell"]["switchable"],
            json!({ "enable": false, "disable": false, "reason": "grant_required" })
        );
        assert_eq!(
            units["shell"]["usable"],
            json!({ "state": "no", "reason": "grant_required" })
        );
        // A grant opened it: the live member has it, and it is usable.
        let opened = agent_units(
            &gated,
            &AgentToolOverrides::default(),
            &Mounted::Live(vec![live(&shell_tools[0])]),
        );
        assert!(is_on(&opened["shell"]), "{:#}", opened["shell"]);
        assert_eq!(opened["shell"]["resolved"]["lock"], "grant_required");
    }

    /// A family the mob's definition does not offer is not offered: it is
    /// never mounted, its enable is not offered, and the reason is named,
    /// whatever the row stores. No profile of this mob uses the shell.
    #[test]
    fn a_family_the_host_does_not_compose_is_not_offered() {
        let stored = overrides(json!({ "shell": "enable" }));
        let units = keyed(family_units(UnitFacts {
            profile: Some(&comms_profile()),
            definition: &mob_of(&comms_profile(), false),
            memory_bound: false,
            overrides: Some(&stored),
            mounted: Some(&Mounted::None),
            live_profile: None,
        }));
        assert_eq!(
            units["shell"]["resolved"],
            json!({ "state": "off", "lock": "not_offered_by_host" })
        );
        assert_eq!(
            units["shell"]["switchable"],
            json!({ "enable": false, "disable": false, "reason": "not_offered_by_host" })
        );
        assert_eq!(
            units["shell"]["usable"],
            json!({ "state": "no", "reason": "not_offered_by_host" })
        );
        assert_eq!(
            units["schedule"]["switchable"],
            json!({ "enable": true, "disable": false, "reason": "not_removed_per_agent" })
        );
    }

    /// A profile that cannot be read here (one bound to a realm profile)
    /// leaves what it would say not known: its preset, and what the next
    /// build mounts of a family the row stores nothing for. What the row
    /// stores still resolves, and comms is on whatever a profile says.
    #[test]
    fn a_profile_that_cannot_be_read_leaves_its_part_not_known() {
        let stored = overrides(json!({ "shell": "enable" }));
        let units = keyed(family_units(UnitFacts {
            profile: None,
            definition: &offering_everything(&comms_profile()),
            memory_bound: false,
            overrides: Some(&stored),
            mounted: Some(&Mounted::None),
            live_profile: None,
        }));
        assert_eq!(units["schedule"]["preset"], "not_known");
        assert_eq!(
            units["schedule"]["resolved"],
            json!({ "state": "not_known" })
        );
        assert_eq!(units["schedule"]["usable"], json!({ "state": "not_known" }));
        assert_eq!(units["shell"]["resolved"], json!({ "state": "on" }));
        assert_eq!(units["memory"]["resolved"], json!({ "state": "not_known" }));
        assert_eq!(units["comms"]["resolved"], json!({ "state": "on" }));
    }

    /// The mob of the rows about a profile bound by reference: `worker`
    /// is inline, `shared` is bound to a realm profile, whose tool
    /// configuration this read does not have.
    fn mob_with_a_profile_bound_by_reference() -> MobDefinition {
        MobDefinition::from_toml(
            "[mob]\nid = \"units\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\n\
             [profiles.worker.tools]\ncomms = true\n\n\
             [profiles.shared]\nrealm_profile = \"shared\"\n",
        )
        .expect("a definition with a profile bound by reference")
    }

    /// The units of an agent of the profile bound by reference, whose
    /// record stores `stored`, where the launch's answer on agent memory
    /// for the profile is a bound.
    fn units_under_the_memory_bound(stored: &AgentToolOverrides) -> Value {
        keyed(family_units(UnitFacts {
            profile: None,
            definition: &mob_with_a_profile_bound_by_reference(),
            memory_bound: true,
            overrides: Some(stored),
            mounted: Some(&Mounted::None),
            live_profile: None,
        }))
    }

    /// An agent of a profile bound by reference whose record already
    /// stores a memory enable, where the launch's answer on agent memory
    /// for the profile is a bound: Core mounts its memory tools by the
    /// stored enable (memory is offered by every definition, and the bound
    /// is no bound on Core's build), so the read answers the family as on,
    /// with no lock, and gives `not_offered_by_host` as the reason the
    /// switch cannot be turned on.
    #[test]
    fn a_stored_memory_enable_on_a_profile_bound_by_reference_reads_on_with_the_switchs_reason() {
        let units = units_under_the_memory_bound(&overrides(json!({ "memory": "enable" })));
        let memory = &units["memory"];
        assert_eq!(memory["override"], json!("enable"), "{memory:#}");
        assert_eq!(memory["resolved"], json!({ "state": "on" }), "{memory:#}");
        assert_eq!(
            memory["switchable"],
            json!({ "enable": false, "disable": false, "reason": "not_offered_by_host" }),
            "{memory:#}"
        );
    }

    /// An agent of a profile bound by reference with no stored choice,
    /// under the same bound: what its next build mounts of memory is not
    /// known here (the realm profile's switch decides it, and it is not
    /// read), so the read answers `not_known` with NO lock: the lock says
    /// "not mounted", and that is not known. The switch still cannot be
    /// turned on, for the same reason.
    #[test]
    fn no_stored_choice_on_a_profile_bound_by_reference_reads_not_known_with_no_lock() {
        let units = units_under_the_memory_bound(&AgentToolOverrides::default());
        let memory = &units["memory"];
        assert_eq!(memory["override"], json!("inherit"), "{memory:#}");
        assert_eq!(
            memory["resolved"],
            json!({ "state": "not_known" }),
            "{memory:#}"
        );
        assert_eq!(
            memory["switchable"],
            json!({ "enable": false, "disable": false, "reason": "not_offered_by_host" }),
            "{memory:#}"
        );
    }

    /// What the read says the next build mounts is what a build mounts:
    /// the families the tool configuration Core resolves for the agent
    /// switches on, and the families of that configuration's tool grant
    /// gate, which a build mounts closed whatever their switch and
    /// whatever the mob's definition offers. For every family, with and
    /// without a stored enable, a profile with and without a gate (the gate names the
    /// shell, WorkGraph and schedule), and a mob whose definition offers
    /// every family and one whose definition offers neither the shell,
    /// image generation nor WorkGraph: the unit is on exactly where a
    /// build mounts the family, locked `grant_required` exactly where it
    /// is mounted behind the gate, and locked `not_offered_by_host`
    /// exactly where it is not mounted and the definition does not offer
    /// it. A stored enable of a family the definition does not offer is
    /// one Core's resolver sets aside, and the stored switch is still
    /// answered. Comms, which no member is built without, is the one
    /// family the read does not take from the resolved configuration.
    #[test]
    fn the_resolved_state_is_what_the_builds_own_rule_gives() {
        let plain = ToolConfig {
            comms: true,
            memory: true,
            ..ToolConfig::default()
        };
        let gated = ToolConfig {
            comms: true,
            grant_gated: meerkat_core::tool_grant::GrantGatedTools::default()
                .with_family("shell")
                .with_family("workgraph")
                .with_family("schedule"),
            ..ToolConfig::default()
        };
        let bounded = [
            ToolFamily::Shell,
            ToolFamily::ImageGeneration,
            ToolFamily::Workgraph,
        ];
        let mut set_aside = 0;
        for (profile, everything) in [
            (&plain, true),
            (&plain, false),
            (&gated, true),
            (&gated, false),
        ] {
            let definition = mob_of(profile, everything);
            for family in ToolFamily::ALL {
                for stored in [None, Some("enable")] {
                    let case = format!("{family:?} stored {stored:?}, everything {everything}");
                    let held = match stored {
                        Some(switch) => {
                            let mut families = serde_json::Map::new();
                            families.insert(family.token().to_owned(), json!(switch));
                            overrides(Value::Object(families))
                        }
                        None => AgentToolOverrides::default(),
                    };
                    let units = keyed(family_units(UnitFacts {
                        profile: Some(profile),
                        definition: &definition,
                        memory_bound: false,
                        overrides: Some(&held),
                        mounted: Some(&Mounted::None),
                        live_profile: None,
                    }));
                    let unit = &units[family.token()];
                    let built = held.to_core().resolve_tools(profile, &definition);
                    let offered = everything || !bounded.contains(&family);
                    assert_eq!(host_offers(&definition, family), offered, "{case}");
                    assert_eq!(
                        unit["override"],
                        json!(stored.unwrap_or("inherit")),
                        "{case}"
                    );
                    if !offered && stored == Some("enable") {
                        // The definition bounds the family: Core's
                        // resolver leaves the stored enable out.
                        assert!(!family.preset(&built), "{case}");
                        set_aside += 1;
                    }
                    let mounted = family == ToolFamily::Comms
                        || family.preset(&built)
                        || family.grant_gated(&built);
                    assert_eq!(
                        unit["resolved"]["state"],
                        if mounted { "on" } else { "off" },
                        "{case}"
                    );
                    assert_eq!(
                        unit["resolved"]["lock"] == "grant_required",
                        family != ToolFamily::Comms && family.grant_gated(&built),
                        "{case}"
                    );
                    assert_eq!(
                        unit["resolved"]["lock"] == "not_offered_by_host",
                        !mounted && !offered,
                        "{case}"
                    );
                }
            }
        }
        // Three bounded families, two profiles: six stored enables that a
        // build sets aside.
        assert_eq!(set_aside, 6);
    }

    /// A mob whose only use of the shell and of WorkGraph is one
    /// profile's tool grant gate: no profile has either switch on. A build
    /// of an agent of that profile mounts both, closed behind the gate,
    /// and the read says so with no stored choice: on, locked
    /// `grant_required`. The definition offers neither to an agent's
    /// enable, since an override must not open what the mob has only
    /// behind a gate: the build's own rule leaves a stored enable out,
    /// the family stays mounted closed, and the enable is answered as not
    /// switchable (the shell as not offered, WorkGraph for its
    /// authority, which is asked first).
    #[test]
    fn a_family_a_mob_has_only_behind_a_gate_is_mounted_closed_and_no_enable_opens_it() {
        let gated = ToolConfig {
            comms: true,
            grant_gated: meerkat_core::tool_grant::GrantGatedTools::default()
                .with_family("shell")
                .with_family("workgraph"),
            ..ToolConfig::default()
        };
        let definition = mob_of(&gated, false);
        let units_of = |held: &AgentToolOverrides| {
            keyed(family_units(UnitFacts {
                profile: Some(&gated),
                definition: &definition,
                memory_bound: false,
                overrides: Some(held),
                mounted: Some(&Mounted::None),
                live_profile: None,
            }))
        };
        for (family, reason) in [
            (ToolFamily::Shell, "not_offered_by_host"),
            (ToolFamily::Workgraph, "grants_authority"),
        ] {
            assert!(!host_offers(&definition, family), "{family:?}");
            for stored in [None, Some("enable")] {
                let case = format!("{family:?} stored {stored:?}");
                let held = match stored {
                    Some(switch) => {
                        let mut families = serde_json::Map::new();
                        families.insert(family.token().to_owned(), json!(switch));
                        overrides(Value::Object(families))
                    }
                    None => AgentToolOverrides::default(),
                };
                // The build's own rule: the enable is left out, the gate
                // stays, and a build mounts a family of its gate closed.
                let built = held.to_core().resolve_tools(&gated, &definition);
                assert!(!family.preset(&built), "{case}");
                assert!(family.grant_gated(&built), "{case}");
                let units = units_of(&held);
                let unit = &units[family.token()];
                assert_eq!(
                    unit["resolved"],
                    json!({ "state": "on", "lock": "grant_required" }),
                    "{case}"
                );
                assert_eq!(
                    unit["usable"],
                    json!({ "state": "no", "reason": "grant_required" }),
                    "{case}"
                );
                assert_eq!(
                    unit["switchable"],
                    json!({ "enable": false, "disable": false, "reason": reason }),
                    "{case}"
                );
                assert_eq!(
                    unit["override"],
                    json!(stored.unwrap_or("inherit")),
                    "{case}"
                );
            }
        }
    }

    /// Which families a definition offers to an agent's enable is the
    /// build's answer, asked through its resolver: the shell, image
    /// generation and WorkGraph while a profile of the mob has them on or
    /// is bound by reference to a realm profile, every other family
    /// always. A family the build starts to bound, or stops bounding,
    /// fails this row: the reference then says the wrong families.
    #[test]
    fn a_definition_offers_a_family_exactly_where_a_build_takes_its_enable() {
        let by_reference = MobDefinition::from_toml(
            "[mob]\nid = \"units\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\n\
             [profiles.worker.tools]\ncomms = true\n\n\
             [profiles.shared]\nrealm_profile = \"shared\"\n",
        )
        .expect("a definition with a profile bound by reference");
        let bounded = [
            ToolFamily::Shell,
            ToolFamily::ImageGeneration,
            ToolFamily::Workgraph,
        ];
        for family in ToolFamily::ALL {
            let is_bounded = bounded.contains(&family);
            assert_eq!(
                host_offers(&mob_of(&comms_profile(), false), family),
                !is_bounded,
                "{family:?}, no profile uses it"
            );
            assert!(
                host_offers(&mob_of(&comms_profile(), true), family),
                "{family:?}, a profile uses it"
            );
            assert!(
                host_offers(&by_reference, family),
                "{family:?}, a profile is bound by reference"
            );
        }
    }

    /// The answer says whether the caller may change the tools as one fact:
    /// `can_change` true and no refusal, or false with the refusal's kind
    /// and that kind's own member. A surface's refusal replaces what the
    /// page said before it, an allowed change and the family's own refusal
    /// alike. The digest and the revision are the ones the page was given,
    /// and a read of a profile alone carries neither.
    #[test]
    fn the_answer_pairs_can_change_with_its_refusal() {
        let session_id = meerkat_core::SessionId::new();
        let page = |change: ToolsChange| ToolsPage {
            profile: "worker".to_owned(),
            spec_digest: Some(Sha256Digest::of(b"row")),
            spec_revision: Some(4),
            session_id: Some(session_id.clone()),
            change,
            access_configured: true,
            removal: REMOVAL_NOT_SUPPORTED,
            units: Vec::new(),
        };
        let allowed = serde_json::to_value(page(ToolsChange::Allowed)).expect("page");
        assert_eq!(allowed["can_change"], json!(true));
        assert!(allowed.get("change_refusal").is_none(), "{allowed:#}");
        assert_eq!(allowed["spec_revision"], json!(4));
        assert_eq!(allowed["session_id"], session_id.to_string());
        assert_eq!(
            allowed["spec_digest"],
            serde_json::to_value(Sha256Digest::of(b"row")).expect("a digest"),
            "{allowed:#}"
        );
        assert!(
            allowed["spec_digest"]
                .as_str()
                .is_some_and(|digest| digest.starts_with("sha256:")),
            "{allowed:#}"
        );
        assert_eq!(allowed["profile"], "worker");
        assert_eq!(allowed["units"], json!([]));
        // A change the rules would hold is written as one the caller may
        // ask: a surface that does not hold it says so in its place.
        let held = serde_json::to_value(page(ToolsChange::Held)).expect("page");
        assert_eq!(held, allowed);

        let denied = serde_json::to_value(page(ToolsChange::Refused(
            ToolsChangeRefusal::change_denied(),
        )))
        .expect("page");
        assert_eq!(denied["can_change"], json!(false));
        assert_eq!(
            denied["change_refusal"],
            json!({ "kind": "change_denied", "change": "tools" })
        );
        let unsupported = serde_json::to_value(page(ToolsChange::Refused(
            ToolsChangeRefusal::unsupported("tool_overrides_in_the_identity_store"),
        )))
        .expect("page");
        assert_eq!(
            unsupported["change_refusal"],
            json!({ "kind": "unsupported", "feature": "tool_overrides_in_the_identity_store" })
        );

        let mut by_the_surface = page(ToolsChange::Allowed);
        by_the_surface.refuse_change(ToolsChangeRefusal::of("access_denied"));
        let by_the_surface = serde_json::to_value(by_the_surface).expect("page");
        assert_eq!(by_the_surface["can_change"], json!(false));
        assert_eq!(
            by_the_surface["change_refusal"],
            json!({ "kind": "access_denied" })
        );
        // The surface's refusal in place of the family's own.
        let mut over_the_familys = page(ToolsChange::Refused(ToolsChangeRefusal::change_denied()));
        over_the_familys.refuse_change(ToolsChangeRefusal::of("access_denied"));
        assert_eq!(
            serde_json::to_value(over_the_familys).expect("page"),
            by_the_surface
        );

        let profile_alone = serde_json::to_value(ToolsPage {
            profile: "worker".to_owned(),
            spec_digest: None,
            spec_revision: None,
            session_id: None,
            change: ToolsChange::Allowed,
            access_configured: true,
            removal: REMOVAL_NOT_SUPPORTED,
            units: Vec::new(),
        })
        .expect("page");
        assert!(profile_alone.get("spec_digest").is_none());
        assert!(profile_alone.get("spec_revision").is_none());
        assert!(profile_alone.get("session_id").is_none());
    }

    /// Under a closed gate on tool choices no unit takes a switch. A unit
    /// whose enable was refused already keeps its own reason; one whose
    /// enable was offered names the gate's, in place of the reason its
    /// disable had; and nothing else of a unit is changed.
    #[test]
    fn under_a_closed_gate_no_unit_takes_a_switch_and_each_says_why() {
        let profile = comms_profile();
        let definition = mob_of(&profile, false);
        let mut units = family_units(UnitFacts {
            profile: Some(&profile),
            definition: &definition,
            memory_bound: false,
            overrides: None,
            mounted: None,
            live_profile: None,
        });
        let before = keyed(units.clone());
        without_choices(&mut units);
        let after = keyed(units);
        let before = before.as_object().expect("the units by family");
        let after = after.as_object().expect("the units by family");
        assert_eq!(after.len(), 8, "{after:?}");
        let mut offered_before = Vec::new();
        for (family, unit) in after {
            let was = &before[family];
            assert_eq!(unit["switchable"]["enable"], json!(false), "{family}");
            assert_eq!(unit["switchable"]["disable"], json!(false), "{family}");
            if was["switchable"]["enable"] == json!(true) {
                offered_before.push(family.as_str());
                assert_eq!(
                    unit["switchable"]["reason"],
                    json!("tool_choices_not_taken_by_this_build"),
                    "{family}"
                );
            } else {
                assert_eq!(
                    unit["switchable"]["reason"], was["switchable"]["reason"],
                    "{family}: its own reason stays"
                );
            }
            let mut rest = unit.clone();
            let mut rest_before = was.clone();
            for value in [&mut rest, &mut rest_before] {
                value.as_object_mut().expect("a unit").remove("switchable");
            }
            assert_eq!(rest, rest_before, "{family}: nothing else changes");
        }
        assert!(offered_before.contains(&"memory"), "{offered_before:?}");
        assert!(
            offered_before.len() < after.len(),
            "a unit with a reason of its own is among them: {offered_before:?}"
        );
    }

    /// The request takes a name, a profile, or both, and no other member.
    #[test]
    fn the_request_names_an_agent_or_a_profile() {
        assert_eq!(
            serde_json::from_value::<ReadTools>(json!({ "name": "scout" })).expect("read"),
            ReadTools::of_agent("scout")
        );
        assert_eq!(
            serde_json::from_value::<ReadTools>(json!({ "profile": "worker" })).expect("read"),
            ReadTools::of_profile("worker")
        );
        assert!(serde_json::from_value::<ReadTools>(json!({ "identity": "scout" })).is_err());
    }

    /// The handover tool: a name of the memory family's vocabulary that a
    /// build mounts with its compactor, outside the memory switch.
    const HANDOVER: &str = meerkat_core::COMPACTION_HANDOVER_TOOL_NAME;

    /// The names of the memory family's vocabulary beside the handover
    /// tool, from the facade's list: the tools the memory switch brings.
    /// What the three rows below stand on is held here: the vocabulary
    /// names the handover tool, and names a tool beside it.
    fn memory_tools_beside_the_handover_tool() -> Vec<String> {
        let vocabulary = meerkat::tool_family_names("memory").expect("the memory family");
        assert!(
            vocabulary.contains(&HANDOVER),
            "the memory family's vocabulary names the handover tool: {vocabulary:?}"
        );
        let beside: Vec<String> = vocabulary
            .into_iter()
            .filter(|name| *name != HANDOVER)
            .map(str::to_owned)
            .collect();
        assert!(!beside.is_empty(), "the memory switch brings a tool");
        beside
    }

    /// The tools given to the read are those of a member whose profile has
    /// memory off and whose session can be compacted: the handover tool,
    /// and no tool of the memory switch (no member is built here). The
    /// memory unit is judged by the switch's names: the next build does not
    /// mount the family, the member does not have it, and it cannot be
    /// used. Its `tools` lists what the member has of the family's whole
    /// table: the handover tool. So the unit reads off with a tool listed,
    /// from a live member and from a recorded build alike.
    #[test]
    fn memory_off_with_the_handover_tool_mounted_reads_off_and_lists_the_handover_tool() {
        memory_tools_beside_the_handover_tool();
        let live_member = Mounted::Live(vec![live("send_message"), live(HANDOVER)]);
        let recorded_build = Mounted::Recorded {
            names: vec!["send_message".to_owned(), HANDOVER.to_owned()],
            as_of_ms: 1_700_000_000_000,
        };
        for (mounted, source) in [(live_member, "live"), (recorded_build, "recorded")] {
            let units = agent_units(&comms_profile(), &AgentToolOverrides::default(), &mounted);
            let memory = &units["memory"];
            assert_eq!(
                json!({
                    "resolved": memory["resolved"],
                    "active_state": memory["active"]["state"],
                    "active_source": memory["active"]["source"],
                    "usable_state": memory["usable"]["state"],
                    "tools": memory["tools"],
                }),
                json!({
                    "resolved": {"state": "off"},
                    "active_state": "off",
                    "active_source": source,
                    "usable_state": "no",
                    "tools": [HANDOVER],
                }),
                "{source}: {memory:#}"
            );
            assert!(!is_on(memory), "{source}");
        }
    }

    /// A profile that has memory on and denies every tool the memory switch
    /// brings reads the profile's lock, though it does not deny the
    /// handover tool: that tool is no tool of the switch, so it keeps
    /// nothing of the family open. The live tools given to the read are
    /// those of a member of that profile: the denied tools are not reached,
    /// the handover tool is. The family cannot be used, for the lock's
    /// reason, and the unit's `tools` lists the handover tool alone.
    #[test]
    fn a_profile_that_denies_the_memory_switchs_tools_alone_reads_the_profiles_lock() {
        let of_the_switch = memory_tools_beside_the_handover_tool();
        let profile = ToolConfig {
            comms: true,
            memory: true,
            deny: of_the_switch.clone(),
            ..ToolConfig::default()
        };
        assert!(!profile.deny.iter().any(|name| name == HANDOVER));
        let mounted = Mounted::Live(
            of_the_switch
                .iter()
                .map(|name| LiveTool {
                    name: name.clone(),
                    reached: false,
                    callable: LiveCallable::Yes,
                })
                .chain([live(HANDOVER)])
                .collect(),
        );
        let units = agent_units(&profile, &AgentToolOverrides::default(), &mounted);
        let memory = &units["memory"];
        assert_eq!(
            json!({
                "resolved": memory["resolved"],
                "usable": memory["usable"],
                "tools": memory["tools"],
            }),
            json!({
                "resolved": {"state": "on", "lock": "profile_denies"},
                "usable": {"state": "no", "reason": "profile_denies"},
                "tools": [HANDOVER],
            }),
            "{memory:#}"
        );
        assert!(!is_on(memory));
    }

    /// A profile that has memory on and denies the handover tool by name
    /// locks nothing of the memory family: the unit reads on with no lock,
    /// from a live member that has the switch's tools, and it is usable.
    /// The live tools given to the read hold the handover tool as a deny by
    /// name leaves it, not reached: the unit's `tools` does not list it.
    /// The unit's entries are the tools its switch brings, so the handover
    /// tool, which no switch brings, has none.
    #[test]
    fn the_handover_tool_denied_by_name_is_not_listed_and_locks_nothing() {
        let of_the_switch = memory_tools_beside_the_handover_tool();
        let profile = ToolConfig {
            comms: true,
            memory: true,
            deny: vec![HANDOVER.to_owned()],
            ..ToolConfig::default()
        };
        let mounted = Mounted::Live(
            of_the_switch
                .iter()
                .map(|name| live(name))
                .chain([LiveTool {
                    name: HANDOVER.to_owned(),
                    reached: false,
                    callable: LiveCallable::Yes,
                }])
                .collect(),
        );
        let units = agent_units(&profile, &AgentToolOverrides::default(), &mounted);
        let memory = &units["memory"];
        let entries: Vec<&str> = memory["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["name"].as_str())
            .collect();
        assert_eq!(
            json!({
                "resolved": memory["resolved"],
                "tools": memory["tools"],
                "entries": entries,
            }),
            json!({
                "resolved": {"state": "on"},
                "tools": of_the_switch,
                "entries": of_the_switch,
            }),
            "{memory:#}"
        );
        assert!(is_on(memory), "{memory:#}");
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod entry_rows {
    use serde_json::json;

    use super::super::tool_overrides::{TOOL_FAMILY_HAS_NO_TABLE, TOOL_GRANT_REQUIRED};
    use super::*;

    fn page_of(profile: &ToolConfig, stored: Option<&AgentToolOverrides>) -> ToolsPage {
        let definition = MobDefinition::from_toml(
            "[mob]\nid = \"entries\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\n\
             [profiles.worker.tools]\ncomms = true\nshell = true\n",
        )
        .expect("a definition");
        ToolsPage {
            profile: "worker".to_owned(),
            spec_digest: None,
            spec_revision: None,
            session_id: None,
            change: ToolsChange::Allowed,
            access_configured: true,
            removal: REMOVAL_NOT_SUPPORTED,
            units: family_units(UnitFacts {
                profile: Some(profile),
                definition: &definition,
                memory_bound: false,
                overrides: stored,
                mounted: None,
                live_profile: None,
            }),
        }
    }

    fn entry<'a>(page: &'a ToolsPage, family: &str, tool: &str) -> &'a ToolEntry {
        page.units
            .iter()
            .find(|unit| unit.id == family)
            .and_then(|unit| unit.entries.iter().find(|entry| entry.name == tool))
            .unwrap_or_else(|| panic!("{family} has an entry for {tool}"))
    }

    /// A caller who adds single tools alone is offered no family's
    /// enable. A unit whose enable was offered names the caller's refusal;
    /// a unit whose enable was refused already keeps its own reason; and
    /// nothing else of the page is changed: a tool the caller's rules give
    /// is still added by its name.
    #[test]
    fn a_caller_who_adds_single_tools_alone_is_offered_no_familys_enable() {
        let mut names = family_tool_names(ToolFamily::Builtins);
        names.sort_unstable();
        let first = names[0];
        let off = ToolConfig {
            comms: true,
            ..ToolConfig::default()
        };
        let mut page = page_of(&off, Some(&AgentToolOverrides::default()));
        page.bound_additions(|tool| tool == first);
        let before = serde_json::to_value(&page).expect("a page");
        page.refuse_family_enables(ENTRY_ACCESS_DENIED);
        let after = serde_json::to_value(&page).expect("a page");

        let units_before = before["units"].as_array().expect("units");
        let units_after = after["units"].as_array().expect("units");
        assert_eq!(units_after.len(), 8, "{after}");
        let mut offered_before = Vec::new();
        let mut refused_before = Vec::new();
        for (was, unit) in units_before.iter().zip(units_after) {
            let family = unit["id"].as_str().expect("a family");
            assert_eq!(unit["switchable"]["enable"], json!(false), "{family}");
            if was["switchable"]["enable"] == json!(true) {
                offered_before.push(family);
                assert_eq!(
                    unit["switchable"]["reason"],
                    json!("access_denied"),
                    "{family}"
                );
            } else {
                refused_before.push(family);
                assert_eq!(
                    unit["switchable"], was["switchable"],
                    "{family}: its own answer stays"
                );
            }
            let mut rest = unit.clone();
            let mut rest_before = was.clone();
            for value in [&mut rest, &mut rest_before] {
                value.as_object_mut().expect("a unit").remove("switchable");
            }
            assert_eq!(rest, rest_before, "{family}: nothing else changes");
        }
        assert!(offered_before.contains(&"builtins"), "{offered_before:?}");
        assert!(!refused_before.is_empty(), "{refused_before:?}");
        assert_eq!(entry(&page, "builtins", first).add, EntryAnswer::yes());
        let mut rest = after.clone();
        let mut rest_before = before.clone();
        for value in [&mut rest, &mut rest_before] {
            value.as_object_mut().expect("a page").remove("units");
        }
        assert_eq!(rest, rest_before, "the page's own members stay");
    }

    /// Every family lists each of its tools, with what the profile gives,
    /// what the record holds and whether the tool can be added and handed
    /// back: a tool of the built-in family the profile does not give can
    /// be added; one the record holds is stored and not added again; one
    /// the profile gives has nothing to add; a tool of a family that has
    /// no table is not added by itself. A page-level refusal and the
    /// caller's rules bound the answers. (The row reads pages it builds; it
    /// saves nothing.)
    #[test]
    fn every_tool_has_an_entry_that_answers_its_adding_and_its_handing_back() {
        let (first, second) = ("apply_patch", "blob_inspect");
        let shell_tool = family_tool_names(ToolFamily::Shell)[0];
        let off = ToolConfig {
            comms: true,
            ..ToolConfig::default()
        };
        let stored = AgentToolOverrides::default().with_tools([first]);
        let page = page_of(&off, Some(&stored));
        for unit in &page.units {
            assert_eq!(
                unit.entries.len(),
                family_tool_names(ToolFamily::parse(unit.id).expect("a family")).len(),
                "{}: one entry per tool",
                unit.id
            );
        }
        assert_eq!(
            serde_json::to_value(entry(&page, "builtins", first)).expect("an entry"),
            json!({
                "name": first, "title": first, "profile": "off", "stored": "add",
                "description": "Apply a patch that adds, deletes, updates, or moves files.",
                "add": {"allowed": false}, "hand_back": {"allowed": true},
            })
        );
        assert_eq!(
            serde_json::to_value(entry(&page, "builtins", second)).expect("an entry"),
            json!({
                "name": second, "title": second, "profile": "off",
                "description": "Inspect a blob in the session blob store without returning raw bytes.",
                "add": {"allowed": true}, "hand_back": {"allowed": true},
            })
        );
        assert_eq!(
            entry(&page, "shell", shell_tool).add,
            EntryAnswer::no(Some(TOOL_FAMILY_HAS_NO_TABLE))
        );
        let whole = serde_json::to_value(&page).expect("a page");
        assert_eq!(whole["access_configured"], json!(true));
        assert_eq!(whole["removal"], json!("not_supported"));

        // The profile gives the family: nothing to add.
        let on = ToolConfig {
            builtins: true,
            ..off.clone()
        };
        let given = page_of(&on, Some(&AgentToolOverrides::default()));
        assert_eq!(
            entry(&given, "builtins", second).add,
            EntryAnswer::no(Some(TOOL_GIVEN_BY_PROFILE))
        );
        assert_eq!(entry(&given, "builtins", second).profile, UnitState::On);

        // The caller's rules give one tool: the other is not added, and
        // handing back asks no unit.
        let mut ruled = page_of(&off, Some(&AgentToolOverrides::default()));
        ruled.bound_additions(|tool| tool == first);
        assert_eq!(entry(&ruled, "builtins", first).add, EntryAnswer::yes());
        assert_eq!(
            entry(&ruled, "builtins", second).add,
            EntryAnswer::no(Some(TOOL_GRANT_REQUIRED))
        );
        assert_eq!(
            entry(&ruled, "builtins", second).hand_back,
            EntryAnswer::yes()
        );

        // The caller changes none of these tools: every answer is no, for
        // the refusal's own reason where it is one of the read's.
        let mut refused = page_of(&off, Some(&stored));
        let reason = entry_reason(&ToolsChangeRefusal::unsupported(TOOL_CHOICES_NOT_TAKEN));
        assert_eq!(reason, TOOL_CHOICES_NOT_TAKEN);
        assert_eq!(
            entry_reason(&ToolsChangeRefusal::change_denied()),
            ENTRY_ACCESS_DENIED
        );
        refused.refuse_entries(reason);
        assert_eq!(
            entry(&refused, "builtins", second).add,
            EntryAnswer::no(Some(TOOL_CHOICES_NOT_TAKEN))
        );
        assert_eq!(
            entry(&refused, "builtins", first).hand_back,
            EntryAnswer::no(Some(TOOL_CHOICES_NOT_TAKEN))
        );
        // The refusal stands on every entry, in place of what the
        // family's own rules said of one tool: a family without a table, a
        // tool the caller's rules do not give, a tool the record holds.
        assert_eq!(
            entry(&refused, "shell", shell_tool).add,
            EntryAnswer::no(Some(TOOL_CHOICES_NOT_TAKEN)),
            "the refusal replaces the reason of a family without a table"
        );
        let mut ungranted = page_of(&off, Some(&stored));
        ungranted.bound_additions(|_| false);
        ungranted.refuse_entries(ENTRY_ACCESS_DENIED);
        for unit in &ungranted.units {
            for entry in &unit.entries {
                assert_eq!(
                    (&entry.add, &entry.hand_back),
                    (
                        &EntryAnswer::no(Some(ENTRY_ACCESS_DENIED)),
                        &EntryAnswer::no(Some(ENTRY_ACCESS_DENIED))
                    ),
                    "{}: {}",
                    unit.id,
                    entry.name
                );
            }
        }
    }
}
