//! Per-agent tool overrides: which tool families one long-term agent
//! mounts beyond its profile's.
//!
//! A profile's tool family switches are a preset. An agent's record may
//! switch a family on (`enable`); a family it does not name follows the
//! profile, now and after every later edit of the profile. The shared
//! profile is never written by an agent's change. No record takes a family
//! away from what the profile gives: the row's value has no such switch,
//! and a request that names `disable` is refused `unsupported`
//! ([`TOOL_FAMILY_NOT_REMOVED_PER_AGENT`]) with nothing written.
//!
//! Beside whole families a record may ADD single tools: each one tool the
//! agent has in addition to whatever its profile gives, mounted without
//! the rest of its family where the profile does not give that family.
//! Only a tool of a family whose tools are added one by one can be named
//! (Core's table, [`meerkat_mob::identity_single_tool_family`]: the
//! built-in family). An addition the record does not hold yet and that
//! only restates what the profile gives is left out, so the agent keeps
//! following its profile; an addition the record holds is carried by every
//! later save, a move to another profile included, so a record never
//! comes to take a tool away. Handing a tool back is saving the set
//! without it.
//!
//! What an override is not:
//!
//! - It lifts no lock. A profile's deny list, its read-only flag and its
//!   tool grant gate are joined in from the role's current profile at every
//!   build of the agent, whatever its overrides say.
//! - It grants nothing. A family whose tools come with a grant is not
//!   switched on per agent: the mob tools (spawn authority over every
//!   profile of the mob, and the wiring tools) and the WorkGraph tools (the
//!   gateway's namespace grant). The comms family is not switchable at all:
//!   no member is built without it.
//! - It is a stored configuration, not a revocation. A saved override
//!   takes effect at the agent's next build. It revokes no grant that was
//!   already issued (a scoped tool grant ends by its revoke or its expiry;
//!   spawn authority and the WorkGraph namespace grant are minted for a
//!   build and end when the agent is next built without the family), and it
//!   stops no call in flight (only a stop of the run does).
//!
//! Where it is stored: in the agent's own identity row, by Core, as a member
//! of the row's spec, so the row's spec digest, revision and receipt cover
//! it. A host's roster row carries none in this release: `DurableAgentSpec`
//! has no such member, and a roster row written as JSON that names one is
//! refused. One consequence is stated here and wherever the overrides are
//! read: the digest of a REGISTERED row
//! ([`crate::identity_first::registered_spec_digest`]) does not cover the
//! overrides, so the send-time spec check does not see a change of them
//! alone. The digest every surface names for an agent, Core's digest of its
//! row's spec, does.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use meerkat_mob::{
    CreatedIdentitySpec, IdentityToolFamily, IdentityToolOverrides, IdentityToolSwitch,
};
use serde::{Deserialize, Serialize};

use super::gate::PeerVisibility;
use super::refusal::{IdentityRefusal, IdentityRefusalKind, RequestProblem};
use super::request::{Requester, RequesterFacts};

/// The feature a tool override is refused `unsupported` with when it would
/// switch on the comms family: no member is built without comms, so the
/// family is not switchable.
pub const TOOL_FAMILY_ALWAYS_ON: &str = "tool_family_always_on";

/// The feature a tool override is refused `unsupported` with when it would
/// switch on a family whose tools come with a grant: the mob tools (spawn
/// authority over every profile of the mob) and the WorkGraph tools (the
/// gateway's namespace grant).
pub const TOOL_FAMILY_GRANTS_AUTHORITY: &str = "tool_family_grants_authority";

/// The feature a tool override is refused `unsupported` with when it names
/// `disable`, for any family: no agent's record takes a family away from
/// what its profile gives. The identity store's row has no value for it,
/// so nothing is held for a decision and nothing is written. The read of
/// an agent's tools names it as the reason `not_removed_per_agent`.
pub const TOOL_FAMILY_NOT_REMOVED_PER_AGENT: &str = "tool_family_not_removed_per_agent";

/// The feature of a family the mob's definition does not offer to an
/// agent's enable (the shell, image generation and
/// WorkGraph where no profile of the mob uses them): it cannot be switched
/// on for one agent. The read of an agent's tools names it as the reason
/// `not_offered_by_host`.
pub const TOOL_FAMILY_NOT_OFFERED_BY_HOST: &str = "tool_family_not_offered_by_host";

/// The feature of a family the profile's tool grant gate names: its
/// members mount it closed until a scoped tool grant opens it, so an
/// enable opens nothing. The read of an agent's tools names it as the
/// reason `grant_required`.
pub const TOOL_FAMILY_GRANT_REQUIRED: &str = "tool_family_grant_required";

/// The feature a request that carries tool overrides is refused
/// `unsupported` with for an agent placed on another host, or bound to an
/// external process: its member is not built from its row here, so the row
/// holds no overrides for it.
pub const TOOL_OVERRIDES_OF_A_PLACED_AGENT: &str = "tool_overrides_of_a_placed_agent";

/// The prefix every feature of a family's switch carries: the read of an
/// agent's tools names such a feature as a reason without it.
pub(crate) const TOOL_FAMILY_FEATURE_PREFIX: &str = "tool_family_";

/// The feature a request that carries tool overrides is refused
/// `unsupported` with when an agent asks for it: this family serves no
/// agent's own request for them. The host's operator sets them, and on the
/// Console the people its access configuration lets.
pub const TOOL_OVERRIDES_BY_AN_AGENT: &str = "tool_overrides_by_an_agent";

/// The feature a request that carries tool overrides is refused
/// `unsupported` with where the identity store's row cannot hold them:
/// nothing is held for a decision and nothing is committed for an override
/// that could not be stored.
pub const TOOL_OVERRIDES_NOT_STORED: &str = "tool_overrides_in_the_identity_store";

/// The feature a request is refused `unsupported` with for a tool choice
/// it would give an agent, change or take back, while the launch's gate on
/// tool choices is closed ([`meerkat_mob::IdentityToolChoiceGate`]). It is
/// Core's own word: Core's writers of an agent's record refuse the same
/// write with it, whoever calls them. The read of an agent's tools names
/// it as the reason a unit takes no enable, and as the feature of the
/// refusal no change is taken for.
pub const TOOL_CHOICES_NOT_TAKEN: &str = meerkat_mob::IDENTITY_TOOL_CHOICE_NOT_TAKEN;

/// The feature a request is refused `unsupported` with for a single tool
/// it adds whose family has no table of its own: such a tool comes with
/// its whole family or not at all. The read of an agent's tools names it
/// as the reason the tool is not addable.
pub const TOOL_FAMILY_HAS_NO_TABLE: &str = "tool_family_has_no_table";

/// The feature a request is refused `unsupported` with for a single tool
/// it adds that is no tool this host makes available.
pub const TOOL_NOT_OFFERED_BY_HOST: &str = "tool_not_offered_by_host";

/// The feature a request is refused `unsupported` with for a single tool
/// it adds that no rule of its caller names: a person adds a tool only
/// where a rule gives the action of assigning tools and lists that tool
/// among its units. The read of an agent's tools names it as the reason
/// the caller may not add the tool.
pub const TOOL_GRANT_REQUIRED: &str = "tool_grant_required";

/// The reason the read of an agent's tools gives for a tool the agent's
/// profile gives already: there is nothing to add.
pub const TOOL_GIVEN_BY_PROFILE: &str = "tool_given_by_profile";

/// The reason the read of an agent's tools gives where the Console has no
/// access configuration: nobody can add a tool until the host lists an
/// administrator.
pub const NO_ACCESS_CONFIGURATION: &str = "no_access_configuration";

/// A reason token that is reserved: nothing in this build gives it. It is
/// kept in the closed list ([`TOOL_REASON_TOKENS`]) so that a client's
/// vocabulary holds it before a build first gives it. Its meaning, should
/// it be built: a tool cannot be handed back while a running helper of the
/// agent still holds it.
pub const TOOL_HELD_BY_A_MEMBER: &str = "tool_held_by_a_member";

/// Every reason token of an agent's single tools, a closed list: what an
/// entry of the read of an agent's tools names as the reason its adding
/// or handing back is refused, and what a save that names a tool is
/// refused with (as the feature of an `unsupported` refusal, or as the
/// kind `access_denied`). A client's closed vocabulary of these reasons is
/// this list: the SDKs' tests compare theirs with it, and a token added
/// here is a change of that vocabulary.
///
/// The order is the documented one. [`TOOL_HELD_BY_A_MEMBER`] is reserved:
/// no read and no save of this build gives it.
pub const TOOL_REASON_TOKENS: [&str; 10] = [
    TOOL_CHOICES_NOT_TAKEN,
    super::tools_read::ENTRY_ACCESS_DENIED,
    NO_ACCESS_CONFIGURATION,
    TOOL_GRANT_REQUIRED,
    TOOL_FAMILY_HAS_NO_TABLE,
    TOOL_GIVEN_BY_PROFILE,
    TOOL_NOT_OFFERED_BY_HOST,
    TOOL_HELD_BY_A_MEMBER,
    TOOL_OVERRIDES_OF_A_PLACED_AGENT,
    TOOL_OVERRIDES_BY_AN_AGENT,
];

/// The family of the tool named `tool`, when it is one an agent may add
/// by itself (Core's table); `None` for any other name.
pub(crate) fn single_tool_family(tool: &str) -> Option<ToolFamily> {
    meerkat_mob::identity_single_tool_family(tool)
        .and_then(|family| ToolFamily::parse(family.token()))
}

/// Whether `tool` is a tool of any family this build mounts.
pub(crate) fn names_a_tool(tool: &str) -> bool {
    ToolFamily::ALL
        .into_iter()
        .any(|family| super::tools_read::family_tool_names(family).contains(&tool))
}

/// Why the single tool `tool` cannot be added to any agent's record, as
/// the feature its refusal names; `None` for a tool a record may hold.
/// The fit of a request, the write of a row and the read of an agent's
/// tools ask here.
pub(crate) fn tool_not_addable(tool: &str) -> Option<&'static str> {
    if single_tool_family(tool).is_some() {
        None
    } else if names_a_tool(tool) {
        Some(TOOL_FAMILY_HAS_NO_TABLE)
    } else {
        Some(TOOL_NOT_OFFERED_BY_HOST)
    }
}

/// One tool family of a profile's tool configuration: a switch of
/// [`meerkat_mob::ToolConfig`], under the name that switch has there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolFamily {
    /// The built-in tools.
    Builtins,
    /// The shell tools.
    Shell,
    /// The comms tools. Not switchable.
    Comms,
    /// The memory tools.
    Memory,
    /// The WorkGraph tools. They come with the gateway's namespace grant.
    Workgraph,
    /// The mob tools. They come with spawn authority and the wiring tools.
    Mob,
    /// The schedule tools.
    Schedule,
    /// The image generation tools.
    ImageGeneration,
}

impl ToolFamily {
    /// Every family, in the order a profile's tool configuration lists
    /// its switches.
    pub const ALL: [Self; 8] = [
        Self::Builtins,
        Self::Shell,
        Self::Comms,
        Self::Memory,
        Self::Workgraph,
        Self::Mob,
        Self::Schedule,
        Self::ImageGeneration,
    ];

    /// The family's token: the name of its switch in a profile's tool
    /// configuration (`builtins`, `shell`, `image_generation`, ...).
    pub fn token(self) -> &'static str {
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

    /// The family of `token`; `None` for a token that names no family.
    pub fn parse(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|family| family.token() == token)
    }

    /// The family's switch in `tools`: the preset a profile gives it.
    pub fn preset(self, tools: &meerkat_mob::ToolConfig) -> bool {
        match self {
            Self::Builtins => tools.builtins,
            Self::Shell => tools.shell,
            Self::Comms => tools.comms,
            Self::Memory => tools.memory,
            Self::Workgraph => tools.workgraph,
            Self::Mob => tools.mob,
            Self::Schedule => tools.schedule,
            Self::ImageGeneration => tools.image_generation,
        }
    }

    /// Why `switch` cannot be stored for the family, as the feature its
    /// refusal names; `None` for a switch an agent's record may hold. A
    /// `disable` is stored for no family
    /// ([`TOOL_FAMILY_NOT_REMOVED_PER_AGENT`]).
    pub fn not_switchable(self, switch: ToolSwitch) -> Option<&'static str> {
        match (self, switch) {
            (_, ToolSwitch::Disable) => Some(TOOL_FAMILY_NOT_REMOVED_PER_AGENT),
            (Self::Comms, ToolSwitch::Enable) => Some(TOOL_FAMILY_ALWAYS_ON),
            (Self::Mob | Self::Workgraph, ToolSwitch::Enable) => Some(TOOL_FAMILY_GRANTS_AUTHORITY),
            (
                Self::Builtins
                | Self::Shell
                | Self::Memory
                | Self::Schedule
                | Self::ImageGeneration,
                ToolSwitch::Enable,
            ) => None,
        }
    }

    /// `tools` with the family's switch off.
    fn switched_off(self, tools: &meerkat_mob::ToolConfig) -> meerkat_mob::ToolConfig {
        let mut tools = tools.clone();
        match self {
            Self::Builtins => tools.builtins = false,
            Self::Shell => tools.shell = false,
            Self::Comms => tools.comms = false,
            Self::Memory => tools.memory = false,
            Self::Workgraph => tools.workgraph = false,
            Self::Mob => tools.mob = false,
            Self::Schedule => tools.schedule = false,
            Self::ImageGeneration => tools.image_generation = false,
        }
        tools
    }

    /// [`Self::not_switchable`] for an agent of a profile whose tool
    /// configuration is `profile`, in a mob whose definition offers the
    /// family (`offered`) or not: the read of an agent's
    /// tools answers each
    /// family's two switches by it. `profile` is `None` for a profile that
    /// cannot be read here (one bound by reference to a realm profile): its
    /// gate is then not known, and only the other reasons are given.
    ///
    /// Beside the family's own reasons, an enable is not taken for a
    /// family the mob's definition does not offer
    /// ([`TOOL_FAMILY_NOT_OFFERED_BY_HOST`]), nor for a family the
    /// profile's tool grant gate names, which a grant opens and a switch
    /// does not ([`TOOL_FAMILY_GRANT_REQUIRED`]). A disable is taken for no
    /// family, whatever the profile and the definition.
    pub fn not_switchable_on(
        self,
        switch: ToolSwitch,
        profile: Option<&meerkat_mob::ToolConfig>,
        offered: bool,
    ) -> Option<&'static str> {
        // What is left is an enable: a disable has the family's own reason.
        if let Some(feature) = self.not_switchable(switch) {
            return Some(feature);
        }
        if !offered {
            return Some(TOOL_FAMILY_NOT_OFFERED_BY_HOST);
        }
        profile
            .is_some_and(|tools| self.grant_gated(tools))
            .then_some(TOOL_FAMILY_GRANT_REQUIRED)
    }

    /// Whether the tool grant gate of `tools` names the family: its members
    /// mount it closed, whatever the profile's switch, until a scoped tool
    /// grant opens it.
    pub fn grant_gated(self, tools: &meerkat_mob::ToolConfig) -> bool {
        tools.grant_gated.families.contains(self.token())
    }

    /// Whether `switch` only restates what a build on `tools`, the tool
    /// configuration of the agent's profile in the mob of `definition`,
    /// runs on already: by the build's own rule
    /// ([`IdentityToolOverrides::resolve_tools`]), the configuration with
    /// the switch is the configuration without it. Such a switch is not
    /// stored, so the agent keeps following its profile's later edits. An
    /// enable the definition sets aside restates nothing: the build is the
    /// same without it only until the definition offers the family, so an
    /// enable restates nothing unless the profile has the family on. A
    /// disable restates nothing either: it is no switch a row holds, and
    /// is refused, never left out.
    pub fn restates(
        self,
        switch: ToolSwitch,
        tools: &meerkat_mob::ToolConfig,
        definition: &meerkat_mob::MobDefinition,
    ) -> bool {
        let (Some(family), Some(stored)) = (
            IdentityToolFamily::parse(self.token()),
            IdentityToolSwitch::parse(switch.token()),
        ) else {
            return false;
        };
        IdentityToolOverrides::from_families([(family, stored)]).resolve_tools(tools, definition)
            == *tools
            && self.preset(tools)
    }
}

/// One family's switch as a request names it. A family that follows its
/// profile has none. An agent's record holds `enable` only: `disable` is
/// kept as a word of the request so that a request that names it is
/// refused for what it asks ([`TOOL_FAMILY_NOT_REMOVED_PER_AGENT`]), at the
/// family's own field, and not as a malformed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolSwitch {
    /// The agent mounts the family.
    Enable,
    /// The agent does not mount the family. No record holds it: a request
    /// that names it is refused.
    Disable,
}

impl ToolSwitch {
    /// The switch's token: `enable` or `disable`.
    pub fn token(self) -> &'static str {
        match self {
            Self::Enable => "enable",
            Self::Disable => "disable",
        }
    }

    /// The switch of `token`; `None` for any other word, `inherit`
    /// included: a family that follows its profile is not named. `disable`
    /// is a switch a request may name and no record may hold
    /// ([`ToolFamily::not_switchable`]).
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "enable" => Some(Self::Enable),
            "disable" => Some(Self::Disable),
            _ => None,
        }
    }
}

/// An agent's tool overrides, normalized: each family it names with its
/// switch, every one of them storable. A family it does not name follows
/// the agent's profile. The empty value is the agent that follows its
/// profile in everything, and is written nowhere: no key in a request's
/// normalized form, none in the agent's row. A value read from its stored
/// form (a change held for a decision) may name a `disable` an earlier
/// build admitted: the one write of a row's overrides refuses it, so it
/// reaches no row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentToolOverrides {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    families: BTreeMap<ToolFamily, ToolSwitch>,
    /// The single tools the agent adds to what its profile gives.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    tools: BTreeSet<String>,
}

impl AgentToolOverrides {
    /// Whether the agent follows its profile in everything: it overrides
    /// no family and adds no tool.
    pub fn is_inherit(&self) -> bool {
        self.families.is_empty() && self.tools.is_empty()
    }

    /// The single tools the agent adds to what its profile gives, by name.
    pub fn tools(&self) -> &BTreeSet<String> {
        &self.tools
    }

    /// These overrides with `tools` as the single tools the agent adds, in
    /// place of the ones it added.
    #[must_use]
    pub fn with_tools(mut self, tools: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.tools = tools.into_iter().map(Into::into).collect();
        self
    }

    /// The families the agent overrides, each with its switch.
    pub fn families(&self) -> &BTreeMap<ToolFamily, ToolSwitch> {
        &self.families
    }

    /// The agent's override of `family`; `None` where it follows its
    /// profile.
    pub fn switch_of(&self, family: ToolFamily) -> Option<ToolSwitch> {
        self.families.get(&family).copied()
    }

    /// These overrides as the identity store's row holds them: Core's
    /// value, family by family under the same tokens.
    pub(crate) fn to_core(&self) -> IdentityToolOverrides {
        IdentityToolOverrides::from_families(self.families.iter().filter_map(|(family, switch)| {
            Some((
                IdentityToolFamily::parse(family.token())?,
                IdentityToolSwitch::parse(switch.token())?,
            ))
        }))
        .with_tools(self.tools.iter().cloned())
    }
}

/// The agent a request's tool overrides are fitted to
/// ([`ToolOverridesRequest::fit_to`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ToolsFit<'a> {
    /// The tool configuration of the agent's profile once the request is
    /// carried out; `None` for a profile that cannot be read here.
    pub(crate) tools: Option<&'a meerkat_mob::ToolConfig>,
    /// The mob's current definition.
    pub(crate) definition: &'a meerkat_mob::MobDefinition,
    /// Whether the launch's answer on agent memory for the profile is a
    /// bound.
    pub(crate) memory_bound: bool,
    /// The set the agent's record holds, where the request does not move
    /// the agent: a family written as the record holds it is no new write.
    /// `None` for a create and for an update that moves the agent.
    pub(crate) stored: Option<&'a AgentToolOverrides>,
    /// The single tools the agent's record holds, whether or not the
    /// request moves the agent: an addition the record holds is carried by
    /// every save. `None` for a create.
    pub(crate) held_tools: Option<&'a BTreeSet<String>>,
    /// Whether the agent is placed on another host or bound to an external
    /// process.
    pub(crate) hosted: bool,
}

/// An agent's tool overrides as a request writes them: the families by
/// their tokens, each with `enable`. Read leniently, so that each entry
/// that cannot be taken (a `disable` among them) is refused at its own
/// field ([`Self::normalized`]) and never as the whole request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ToolOverridesRequest {
    /// The families the request overrides. A family it does not name
    /// follows the agent's profile; an empty map names none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub families: BTreeMap<String, String>,
    /// The single tools the request adds to what the agent's profile
    /// gives, by name: the whole list the agent's record is to hold. A
    /// tool the record holds and this list leaves out is handed back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
}

impl ToolOverridesRequest {
    /// The overrides of `families`, each a family's token with its
    /// switch's token.
    pub fn of<const N: usize>(families: [(&str, &str); N]) -> Self {
        Self {
            families: families
                .into_iter()
                .map(|(family, switch)| (family.to_owned(), switch.to_owned()))
                .collect(),
            tools: Vec::new(),
        }
    }

    /// These overrides with `tools` as the single tools they add.
    #[must_use]
    pub fn with_tools<const N: usize>(mut self, tools: [&str; N]) -> Self {
        self.tools = tools.into_iter().map(str::to_owned).collect();
        self
    }

    /// Fit these overrides, as a request writes them at its member `field`,
    /// to the agent they are for, before the request is normalized.
    /// `tools` is the tool configuration of the agent's profile (`None`
    /// for a profile that cannot be read here), `definition` the mob's
    /// current definition, which says whether a family is offered to an
    /// agent's enable, and `hosted` whether the agent
    /// is placed on another host or bound to an external process.
    /// `stored` is the set the agent's record holds, for an update that
    /// does not move the agent: a family written with the value the
    /// record already holds is not a new write, so it is carried unchanged
    /// and not judged, and a request that restates the whole set is judged
    /// only for the families it changes. It is `None` for a create and
    /// for an update that moves the agent, where every family the request
    /// names is judged, on the new profile.
    ///
    /// What the read of an agent's tools answers as not switchable is
    /// refused here by the same rule ([`ToolFamily::not_switchable_on`]),
    /// `unsupported` at the family's field: the family's own reasons (a
    /// disable of any family among them), an enable of a family the
    /// definition does not offer, an enable of a family the profile's tool
    /// grant gate names. A hosted agent holds none
    /// ([`TOOL_OVERRIDES_OF_A_PLACED_AGENT`], at `field`), whatever
    /// families the request names. A switch that only restates what a
    /// build on the profile runs on already ([`ToolFamily::restates`]) is
    /// left out, so it is not stored and the agent keeps following its
    /// profile. A name that is no family and a value that is no switch
    /// are left for [`Self::normalized`], which refuses them at the
    /// family's field.
    pub fn fit(
        &mut self,
        tools: Option<&meerkat_mob::ToolConfig>,
        definition: &meerkat_mob::MobDefinition,
        memory_bound: bool,
        stored: Option<&AgentToolOverrides>,
        hosted: bool,
        field: &str,
    ) -> Result<(), IdentityRefusal> {
        self.fit_to(
            &ToolsFit {
                tools,
                definition,
                memory_bound,
                stored,
                held_tools: stored.map(AgentToolOverrides::tools),
                hosted,
            },
            field,
        )
    }

    /// [`Self::fit`] to `agent`, which also says which single tools the
    /// agent's record holds where the request moves the agent.
    ///
    /// The single tools the request adds are fitted after its families. A
    /// tool the record holds is carried as it is, on a move too. A new
    /// one that no record may hold is refused `unsupported` at
    /// `field.tools[i]` ([`tool_not_addable`]): a tool of a family that
    /// has no table ([`TOOL_FAMILY_HAS_NO_TABLE`]), a name that is no tool
    /// of this host ([`TOOL_NOT_OFFERED_BY_HOST`]). A new one that only
    /// restates what the agent has without it (its family is on in the
    /// profile, or the same request enables the family) is left out, so
    /// it is not stored and the agent keeps following its profile.
    pub(crate) fn fit_to(
        &mut self,
        agent: &ToolsFit<'_>,
        field: &str,
    ) -> Result<(), IdentityRefusal> {
        let ToolsFit {
            tools,
            definition,
            memory_bound,
            stored,
            held_tools,
            hosted,
        } = *agent;
        if hosted && !(self.families.is_empty() && self.tools.is_empty()) {
            return Err(unsupported(TOOL_OVERRIDES_OF_A_PLACED_AGENT).at(field));
        }
        let mut left_out = Vec::new();
        for (index, name) in self.tools.iter().enumerate() {
            if held_tools.is_some_and(|held| held.contains(name)) {
                continue;
            }
            if let Some(feature) = tool_not_addable(name) {
                return Err(unsupported(feature).at(format!("{field}.tools[{index}]")));
            }
            let Some(family) = single_tool_family(name) else {
                continue;
            };
            let enabled_here = self
                .families
                .get(family.token())
                .is_some_and(|switch| switch == ToolSwitch::Enable.token());
            if enabled_here || tools.is_some_and(|tools| family.preset(tools)) {
                left_out.push(name.clone());
            }
        }
        self.tools.retain(|name| !left_out.contains(name));
        let mut restated = Vec::new();
        for (name, value) in &self.families {
            let (Some(family), Some(switch)) = (ToolFamily::parse(name), ToolSwitch::parse(value))
            else {
                continue;
            };
            // A family written with the value the record holds is no new
            // write: it is carried unchanged, neither judged nor left out.
            if writes_what_is_stored(stored, family, switch) {
                continue;
            }
            let offered = offers_enable(definition, memory_bound, family);
            if let Some(refusal) = switch_refusal(family, switch, tools, offered, field) {
                return Err(refusal);
            }
            if tools.is_some_and(|tools| family.restates(switch, tools, definition)) {
                restated.push(name.clone());
            }
        }
        for name in restated {
            self.families.remove(&name);
        }
        Ok(())
    }

    /// The request's overrides, normalized, as `requester` asks for them at
    /// the request's member `field` (`agents[0].tool_overrides`,
    /// `set.tool_overrides`). Refused, each at the field it concerns:
    ///
    /// - `unsupported` ([`TOOL_OVERRIDES_BY_AN_AGENT`]) at `field` when an
    ///   agent asks;
    /// - `invalid_request` (`malformed`) at `field.families.<name>` for a
    ///   name that is no family, and for a value that is neither `enable`
    ///   nor `disable` (`inherit` included: such a family is left out);
    /// - `unsupported` at `field.families.<family>` for a switch no
    ///   agent's record may hold ([`ToolFamily::not_switchable`]): a
    ///   `disable` of any family, and an enable of a family that is not
    ///   switched per agent.
    pub fn normalized(
        &self,
        requester: &Requester,
        field: &str,
    ) -> Result<AgentToolOverrides, IdentityRefusal> {
        if matches!(requester, Requester::Agent { .. }) {
            return Err(unsupported(TOOL_OVERRIDES_BY_AN_AGENT).at(field));
        }
        let malformed = || {
            IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Malformed,
            })
        };
        let mut tools = BTreeSet::new();
        for (index, name) in self.tools.iter().enumerate() {
            // A name written twice is one addition; an empty one is none.
            if name.is_empty() {
                return Err(malformed().at(format!("{field}.tools[{index}]")));
            }
            tools.insert(name.clone());
        }
        let mut families = BTreeMap::new();
        for (name, value) in &self.families {
            let at = format!("{field}.families.{name}");
            let Some(family) = ToolFamily::parse(name) else {
                return Err(malformed().at(at));
            };
            let Some(switch) = ToolSwitch::parse(value) else {
                return Err(malformed().at(at));
            };
            if let Some(feature) = family.not_switchable(switch) {
                return Err(unsupported(feature).at(at));
            }
            families.insert(family, switch);
        }
        Ok(AgentToolOverrides { families, tools })
    }
}

fn unsupported(feature: &str) -> IdentityRefusal {
    IdentityRefusal::new(IdentityRefusalKind::Unsupported {
        feature: feature.to_owned(),
    })
}

/// The standing of `requester` for a change of tools, at the request's
/// member `field`: the one check every such change passes, whether the
/// request NAMES tool overrides (a create, an update) or an update CARRIES
/// the set an agent's record holds onto another profile or other authority
/// labels. So a requester that could not write an override cannot cause
/// one to stand where the rules judge it anew. Refused:
///
/// - `unsupported` ([`TOOL_OVERRIDES_BY_AN_AGENT`]) for an agent;
/// - for a caller whose surface refuses it tools, a refusal the surface
///   answers with its own ([`IdentityRefusal::refused_by_the_surface`]).
pub(crate) fn tools_change_standing(
    requester: &RequesterFacts,
    field: &str,
) -> Result<(), IdentityRefusal> {
    if matches!(requester.requester, Requester::Agent { .. }) {
        return Err(unsupported(TOOL_OVERRIDES_BY_AN_AGENT).at(field));
    }
    if requester.tools_by_surface == ToolsBySurface::Refused {
        return Err(IdentityRefusal::new(IdentityRefusalKind::ToolsChangeDenied)
            .at(field)
            .refused_by_the_surface());
    }
    Ok(())
}

/// What the surface a change arrived on says of a change of tools by its
/// caller.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ToolsBySurface {
    /// Nothing: the family alone judges it.
    #[default]
    Left,
    /// It refuses its caller every change of tools.
    Refused,
    /// It judges by its caller's right on the agent the change is about:
    /// the caller's view of the mob answers it, and a call that has no
    /// view to ask is refused, never passed.
    ByRight,
}

/// The view of the mob's agents a requester's call has, as a change of
/// tools asks it whose tools the requester's surface lets it change
/// ([`PeerVisibility::may_change_tools`]). Two are equal when they are one
/// view.
#[derive(Clone)]
pub(crate) struct ToolsView(pub(crate) Arc<dyn PeerVisibility>);

impl PartialEq for ToolsView {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ToolsView {}

// A requester's facts are a released type that a host's own code passes
// across `catch_unwind`, and they hold this view: the view keeps them
// unwind safe. It is asked through `&self` alone, for the life of the facts
// that hold it, and those facts never change through it, so a panic that
// unwinds past them leaves nothing of them half-written. What the view's
// own implementor keeps behind its reference stays that implementor's to
// keep whole, as it is for every other holder of the same `Arc`.
impl std::panic::UnwindSafe for ToolsView {}
impl std::panic::RefUnwindSafe for ToolsView {}

impl std::fmt::Debug for ToolsView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ToolsView")
    }
}

/// An agent as a change of tools asks a requester's right on it: its name,
/// its profile and its labels, as its record reads them, as an update
/// would leave them, or as a create would make them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ToolsAgent<'a> {
    /// The agent's name.
    pub(crate) name: &'a str,
    /// Its profile.
    pub(crate) profile: &'a str,
    /// Every label its record carries.
    pub(crate) labels: &'a BTreeMap<String, String>,
}

/// The right of `requester` to change the tools of `agents`, at the
/// request's member `field`: asked of the view the requester's call has,
/// once for each agent, where a change names tool overrides or carries the
/// set an agent's record holds. `agents` is the agent a create would make;
/// for an update, the agent as its record stands and as the update leaves
/// it, and the right must hold on both: a requester can neither change the
/// tools of an agent it has no right on, nor cause a set to stand on an
/// agent it would have none on. (An update that leaves the agent with no
/// overrides at all leaves no set to stand: it gives the agent as it is
/// alone.) A call with no view is asked nothing here, unless its surface
/// judges by the caller's right ([`ToolsBySurface::ByRight`]): such a call
/// has nothing to answer the right with, and is refused.
/// A refusal is the surface's own to answer
/// ([`IdentityRefusal::refused_by_the_surface`]), as for a caller its
/// surface refuses every change of tools ([`tools_change_standing`]). The
/// host's rules for a change of tools are asked after this, and are not
/// asked for a requester refused here.
pub(crate) fn tools_change_right(
    requester: &RequesterFacts,
    agents: &[ToolsAgent<'_>],
    field: &str,
) -> Result<(), IdentityRefusal> {
    let given = match (&requester.tools_view, requester.tools_by_surface) {
        (Some(ToolsView(view)), _) => agents
            .iter()
            .all(|agent| view.may_change_tools(agent.name, agent.profile, agent.labels)),
        (None, ToolsBySurface::ByRight) => false,
        (None, ToolsBySurface::Left | ToolsBySurface::Refused) => true,
    };
    if given {
        return Ok(());
    }
    Err(IdentityRefusal::new(IdentityRefusalKind::ToolsChangeDenied)
        .at(field)
        .refused_by_the_surface())
}

/// The refusal of `switch` for `family`, written under the member `field`,
/// for an agent of a profile whose tool configuration is `tools` in a mob
/// whose definition offers the family (`offered`) or not: `unsupported` at
/// `field.families.<family>` with the feature
/// [`ToolFamily::not_switchable_on`] gives, and `None` for a switch the
/// agent's record may hold. The request's fit ([`ToolOverridesRequest::fit`])
/// and the write of a row ([`set_row_tool_overrides`]) both ask here, so
/// they refuse the same switches at the same field.
fn switch_refusal(
    family: ToolFamily,
    switch: ToolSwitch,
    tools: Option<&meerkat_mob::ToolConfig>,
    offered: bool,
    field: &str,
) -> Option<IdentityRefusal> {
    family
        .not_switchable_on(switch, tools, offered)
        .map(|feature| unsupported(feature).at(format!("{field}.families.{}", family.token())))
}

/// Whether the mob of `definition` offers `family` to an agent's enable:
/// whether a build of an agent's member takes its row's enable of the
/// family under that definition. The answer is the build's own: the
/// family's enable is resolved by the build's rule
/// ([`IdentityToolOverrides::resolve_tools`]) on a tool configuration that
/// has the family off, and the family is offered when the build took it.
/// No rule of which families a definition bounds is kept here, so the read
/// of an agent's tools, the write of its row and a build cannot differ on
/// it. (Today the build bounds the shell, image generation and WorkGraph:
/// each is offered while a profile of the mob has it on, or is bound by
/// reference to a realm profile.)
///
/// An enable the row's value refuses for every agent (the comms family,
/// the mob family) is no matter of what a definition offers: such a
/// family is answered as offered, and its own reason refuses the switch
/// ([`ToolFamily::not_switchable`]). So is a family the row's value has no
/// name for.
pub(crate) fn host_offers(definition: &meerkat_mob::MobDefinition, family: ToolFamily) -> bool {
    let Some(stored) = IdentityToolFamily::parse(family.token()) else {
        return true;
    };
    let enable = IdentityToolOverrides::from_families([(stored, IdentityToolSwitch::Enable)]);
    if enable.validate().is_err() {
        return true;
    }
    // A configuration with the family off: the build took the enable when
    // it switched the family on there.
    let off = family.switched_off(&meerkat_mob::ToolConfig::default());
    enable.resolve_tools(&off, definition) != off
}

/// Whether a request writes, for `family`, the value the agent's record
/// already holds (`stored`): such a family is not a new write. The fit of
/// a request and the write of a row ask here, so they exempt the same
/// families. `stored` is `None` where nothing is exempt: a create, and an
/// update that moves the agent.
fn writes_what_is_stored(
    stored: Option<&AgentToolOverrides>,
    family: ToolFamily,
    switch: ToolSwitch,
) -> bool {
    stored.is_some_and(|stored| stored.switch_of(family) == Some(switch))
}

/// Whether an enable of `family` is offered to an agent of the mob of
/// `definition`: what the definition offers ([`host_offers`]), and, for
/// the memory family, not where the launch's answer for the agent's
/// profile is a bound (`memory_bound`: the host said no agent memory for
/// the profile, or the profile is bound by reference and the host gave no
/// answer). There an enable would mount Core's memory tools while the
/// agent's own memory (the recorder tool and the build's memory section)
/// stays withheld, so it is not taken. The fit of a request, the write of
/// a row and the read of an agent's tools ask here.
pub(crate) fn offers_enable(
    definition: &meerkat_mob::MobDefinition,
    memory_bound: bool,
    family: ToolFamily,
) -> bool {
    !(family == ToolFamily::Memory && memory_bound) && host_offers(definition, family)
}

/// The tool configuration of the profile `profile` as the mob's
/// `definition` holds it: `None` for a profile the mob lacks and for one
/// bound by reference to a realm profile, whose configuration is not read
/// here.
pub(crate) fn profile_tools<'a>(
    definition: &'a meerkat_mob::MobDefinition,
    profile: &str,
) -> Option<&'a meerkat_mob::ToolConfig> {
    definition
        .profiles
        .iter()
        .find_map(|(name, binding)| {
            if name.as_str() == profile {
                binding.as_inline()
            } else {
                None
            }
        })
        .map(|profile| &profile.tools)
}

/// Whether the identity store's row can hold an agent's tool overrides.
///
/// Core's row spec ([`CreatedIdentitySpec`]) has a member for them
/// (`tool_overrides`), so it can, and this answers true. Where it answered
/// false, a request that would store a non-empty override was refused
/// `unsupported` ([`TOOL_OVERRIDES_NOT_STORED`]) once every other check
/// passed, before anything was held or committed; the branches that ask
/// are still in the family. This function, with [`row_tool_overrides`] and
/// [`set_row_tool_overrides`], is the whole seam between the family and
/// the row's member.
pub(crate) const fn row_holds_tool_overrides() -> bool {
    true
}

/// The tool overrides the agent's row `spec` holds
/// (`CreatedIdentitySpec.tool_overrides`), family by family under the same
/// tokens; none for a row that names none.
pub(crate) fn row_tool_overrides(spec: &CreatedIdentitySpec) -> AgentToolOverrides {
    AgentToolOverrides {
        families: spec
            .tool_overrides
            .families()
            .iter()
            .filter_map(|(family, switch)| {
                Some((
                    ToolFamily::parse(family.token())?,
                    ToolSwitch::parse(switch.token())?,
                ))
            })
            .collect(),
        tools: spec.tool_overrides.tools().clone(),
    }
}

/// Write `overrides` into the agent's row `spec`, replacing what it held:
/// the one write of an agent's tool overrides into its row, which the
/// create and the update of an agent both pass. It is callable inside this
/// module tree only.
///
/// The write judges what it writes, of the row and the mob as they are
/// when it is made: the row's own profile and placement, and the mob's
/// `definition`. So a change a person held earlier is judged when it is
/// carried out, not as it stood when it was asked for. Refused, with
/// `spec` as it was:
///
/// - `unsupported` ([`TOOL_OVERRIDES_OF_A_PLACED_AGENT`]) at `field` for a
///   row placed on another host or bound to an external process, unless
///   the overrides are empty;
/// - `unsupported` at `field.families.<family>` for a switch the request's
///   fit refuses too ([`ToolOverridesRequest::fit`]): the family's own
///   reasons (a disable of any family among them), an enable of a family
///   the host does not compose, an enable of a family the profile's tool
///   grant gate names;
/// - `unsupported` ([`TOOL_OVERRIDES_NOT_STORED`]) at `field` for a family
///   the row's value has no name for.
///
/// The fit and this write refuse the same switches. Where one request
/// holds two switches neither may take, they may name different families
/// first: the fit walks the families by name, this write in the families'
/// own order. Both refuse the whole.
///
/// A stored choice is a request. What a build mounts is bounded by the
/// profile's tool grant gate, its deny list and its read-only flag, and by
/// the mob's current definition: a stored enable is taken only while the
/// definition offers the family ([`host_offers`]). This write refuses a new
/// choice that could not take effect;
/// a choice stored earlier stays stored when the profile or the mob
/// changes under it, and the build bounds it.
pub(in crate::identity_creation) fn set_row_tool_overrides(
    spec: &mut CreatedIdentitySpec,
    overrides: &AgentToolOverrides,
    definition: &meerkat_mob::MobDefinition,
    memory_bound: bool,
    stored: Option<&AgentToolOverrides>,
    field: &str,
) -> Result<(), IdentityRefusal> {
    if spec.is_hosted() && !overrides.is_inherit() {
        return Err(unsupported(TOOL_OVERRIDES_OF_A_PLACED_AGENT).at(field));
    }
    // A single tool the row holds is carried; a new one must be a tool a
    // record may hold (see [`ToolOverridesRequest::fit_to`]). The row's own
    // set, as it is when this write runs, says which ones it holds.
    for (index, name) in overrides.tools().iter().enumerate() {
        if spec.tool_overrides.tools().contains(name) {
            continue;
        }
        if let Some(feature) = tool_not_addable(name) {
            return Err(unsupported(feature).at(format!("{field}.tools[{index}]")));
        }
    }
    let tools = profile_tools(definition, spec.profile.as_str());
    for (family, switch) in overrides.families() {
        // A family written with the value the row holds is no new write
        // (see [`ToolOverridesRequest::fit`]): `stored` is the row's set as
        // it is when this write runs, `None` for a new row and for a row
        // whose agent the same change moves.
        if writes_what_is_stored(stored, *family, *switch) {
            continue;
        }
        let offered = offers_enable(definition, memory_bound, *family);
        if let Some(refusal) = switch_refusal(*family, *switch, tools, offered, field) {
            return Err(refusal);
        }
    }
    let held = overrides.to_core();
    // Every family is written or none is: a family the row's value has no
    // name for is refused, never left out.
    if held.families().len() != overrides.families().len()
        || held.tools().len() != overrides.tools().len()
    {
        return Err(unsupported(TOOL_OVERRIDES_NOT_STORED).at(field));
    }
    spec.tool_overrides = held;
    Ok(())
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::tools_read::{
        ENTRY_ACCESS_DENIED, Mounted, ToolsChangeRefusal, UnitFacts, entry_reason, family_units,
    };
    use super::*;

    /// The closed list is the ten documented tokens, each once, in the
    /// documented order: the literal strings a client's vocabulary holds.
    /// A token added, dropped, renamed or moved fails here, where the
    /// clients' own lists are compared with this one.
    #[test]
    fn the_reason_tokens_are_the_ten_documented_ones_each_once_in_order() {
        assert_eq!(
            TOOL_REASON_TOKENS,
            [
                "tool_choices_not_taken_by_this_build",
                "access_denied",
                "no_access_configuration",
                "tool_grant_required",
                "tool_family_has_no_table",
                "tool_given_by_profile",
                "tool_not_offered_by_host",
                "tool_held_by_a_member",
                "tool_overrides_of_a_placed_agent",
                "tool_overrides_by_an_agent",
            ]
        );
        let once: BTreeSet<&str> = TOOL_REASON_TOKENS.into_iter().collect();
        assert_eq!(once.len(), TOOL_REASON_TOKENS.len(), "no token twice");
    }

    /// Every reason this build's read and save name for a single tool is a
    /// member of the closed list: each constant a reason is written from,
    /// what a tool that cannot be added is refused with, what a refusal of
    /// every change is said with on an entry, and every reason the units
    /// of a read carry on an entry, for a profile that gives a family and
    /// one that does not, with and without a stored choice.
    #[test]
    fn every_reason_a_read_or_a_save_names_for_a_tool_is_in_the_closed_list() {
        let listed = |token: &str| TOOL_REASON_TOKENS.contains(&token);
        for token in [
            TOOL_CHOICES_NOT_TAKEN,
            ENTRY_ACCESS_DENIED,
            crate::rpc::identity_methods::TOOLS_CHANGE_ACCESS_DENIED,
            NO_ACCESS_CONFIGURATION,
            TOOL_GRANT_REQUIRED,
            TOOL_FAMILY_HAS_NO_TABLE,
            TOOL_GIVEN_BY_PROFILE,
            TOOL_NOT_OFFERED_BY_HOST,
            TOOL_HELD_BY_A_MEMBER,
            TOOL_OVERRIDES_OF_A_PLACED_AGENT,
            TOOL_OVERRIDES_BY_AN_AGENT,
        ] {
            assert!(listed(token), "{token} is in the closed list");
        }

        // A tool no record may hold: one of a family with no table, and a
        // name that is no tool. A tool of the built-in family may be held.
        assert_eq!(tool_not_addable("datetime"), None);
        for name in ["memory_search", "no_such_tool"] {
            let feature = tool_not_addable(name).expect("not addable");
            assert!(listed(feature), "{name}: {feature}");
        }

        // A refusal of every change, as an entry says it: the refusal's
        // own feature where it is a reason token, `access_denied` for any
        // other refusal.
        for refusal in [
            ToolsChangeRefusal::unsupported(TOOL_CHOICES_NOT_TAKEN),
            ToolsChangeRefusal::unsupported(TOOL_OVERRIDES_BY_AN_AGENT),
            ToolsChangeRefusal::unsupported(TOOL_OVERRIDES_OF_A_PLACED_AGENT),
            ToolsChangeRefusal::unsupported(TOOL_OVERRIDES_NOT_STORED),
            ToolsChangeRefusal::change_denied(),
            ToolsChangeRefusal::of("owner_read_only"),
            ToolsChangeRefusal::of("read_only"),
        ] {
            let reason = entry_reason(&refusal);
            assert!(listed(reason), "{refusal:?}: {reason}");
        }

        // The units of a read: every reason an entry carries.
        let definition = meerkat_mob::MobDefinition::from_toml(
            "[mob]\nid = \"reasons\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\n\
             [profiles.worker.tools]\ncomms = true\n",
        )
        .expect("a definition");
        let plain = meerkat_mob::ToolConfig {
            comms: true,
            ..meerkat_mob::ToolConfig::default()
        };
        let with_families = meerkat_mob::ToolConfig {
            comms: true,
            builtins: true,
            memory: true,
            ..meerkat_mob::ToolConfig::default()
        };
        let nothing = AgentToolOverrides::default();
        let a_tool = AgentToolOverrides::default().with_tools(["datetime"]);
        let no_member = Mounted::None;
        let mut entries = 0;
        for profile in [&plain, &with_families] {
            for overrides in [None, Some(&nothing), Some(&a_tool)] {
                let units = family_units(UnitFacts {
                    profile: Some(profile),
                    definition: &definition,
                    memory_bound: false,
                    overrides,
                    mounted: overrides.map(|_| &no_member),
                    live_profile: None,
                });
                for entry in units.iter().flat_map(|unit| &unit.entries) {
                    entries += 1;
                    for reason in [entry.add.reason, entry.hand_back.reason]
                        .into_iter()
                        .flatten()
                    {
                        assert!(listed(reason), "{}: {reason}", entry.name);
                    }
                }
            }
        }
        assert!(entries > 0, "the reads list tools");
    }
}
