//! The member tool grant gate a member's next build resolves, as the grant
//! surfaces read it: the member's own gate (from the profile its build runs
//! on, or its role's current gate for a store-owned identity declared with
//! its role's named profile) joined with its role's current gate. Nothing
//! here is stored and nothing is woken: the reads are the roster entry, the
//! identity's sealed intent, the definition, the realm profile store and the
//! published machine state. The one write is a grant to a member identity,
//! which the mob's actor commits against its live roster.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use meerkat_core::tool_grant::GrantGatedTools;

use crate::definition::MobDefinition;
use crate::error::MobError;
use crate::identity::{DesiredProfileSource, IdentityIntent, IdentityStoredObservation};
use crate::ids::{AgentIdentity, ProfileName};
use crate::profile::{Profile, ToolConfig};

/// A scoped tool grant to a mob member identity, as
/// [`super::MobHandle::grant_member_tool`] issues it: its subject is the
/// identity in the mob's live incarnation.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone)]
pub struct MemberToolGrant {
    /// What the grant opens.
    pub target: meerkat_core::tool_grant::ToolGrantTarget,
    /// Who issues it.
    pub issuer: meerkat_core::tool_grant::ToolGrantIssuer,
    /// Why, as the issuer records it.
    pub reason: Option<String>,
    /// How long it lives.
    pub window: meerkat_runtime::tool_grant::ToolGrantWindow,
    /// The run it is scoped to, when it is: the run of the session the mob
    /// holds for the identity as the grant is made. It opens its target in
    /// that run only and ends with it. `None` for a grant bounded by its
    /// window only.
    pub run_scope: Option<meerkat_core::RunId>,
}

/// Why [`super::MobHandle::grant_member_tool`] issued no grant.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, thiserror::Error)]
pub enum MemberToolGrantError {
    /// The mob refused: the identity is not in the roster, or no longer bound
    /// to a member ([`MobError::MemberNotFound`]), or the mob cannot take the
    /// command.
    #[error(transparent)]
    Mob(MobError),
    /// The runtime's grant service refused the grant.
    #[error(transparent)]
    Grant(meerkat_runtime::tool_grant::ToolGrantServiceError),
    /// The mob runs without a runtime, which holds no scoped tool grants.
    #[error("this mob runs without a runtime, so it holds no scoped tool grants")]
    NoRuntime,
}

/// What a member build that its host holds for tools it has not published
/// yet (the `ToolsNotPublished` run-start hold) leaves to the release of
/// that hold: the tool names of the build's own grant gate.
///
/// Such a build comes before the tools its host publishes for the member,
/// so its own gate cannot tell a name the host is about to publish from a
/// name that nothing will ever provide: judged at the build, a gate that
/// named a host tool refused it, and the member was left broken. The build
/// is therefore given each tool name of its own gate as an entry the gate
/// installs where the build mounts the tool
/// (`SessionBuildOptions::grant_gated_tools_where_mounted`): such an entry
/// never refuses the build, and it gates the tool from the moment it
/// appears. The names are judged where the host releases the hold
/// (`meerkat::judge_held_member_grant_gate`), when it says the tools are
/// published and before the member starts a run: a name nothing provides
/// then, or one the build's tool policy refused, breaks the member with the
/// gate's refusal, and the hold stays.
///
/// Only the tool names move. The families, the MCP servers and the
/// unconfigured-servers mode of the own gate stay own entries and are
/// judged at the build, as before: a family and a server are no host's to
/// publish later. The own gate stays `Some`, emptied of its tool names or
/// not: a member build always names its gate.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HeldBuildGate {
    /// The tool names the build's own gate named.
    pub(crate) names: BTreeSet<meerkat_core::types::ToolName>,
    /// A tool source the build names may still provide a tool after the
    /// build: an MCP server the gate gates that the build does not
    /// configure, or a declared MCP server that maps no tool names. While
    /// one may, a build refuses no gated name for being mounted nowhere,
    /// and neither does the release.
    pub(crate) sources_may_follow: bool,
}

#[cfg(feature = "runtime-adapter")]
impl HeldBuildGate {
    /// Move the tool names of `build`'s own grant gate to the entries its
    /// gate installs where the build mounts the tool, and answer what the
    /// release of the build's hold judges. `None`, with nothing moved, for
    /// a build whose own gate names no tool.
    pub(crate) fn leave_to_the_release(
        build: &mut meerkat_core::service::SessionBuildOptions,
    ) -> Option<Self> {
        let own = build.grant_gated_tools.as_mut()?;
        if own.tools.is_empty() {
            return None;
        }
        let names: BTreeSet<meerkat_core::types::ToolName> = own.tools.iter().cloned().collect();
        own.tools.clear();
        let where_mounted = build
            .grant_gated_tools_where_mounted
            .get_or_insert_with(GrantGatedTools::default);
        where_mounted.tools.extend(names.iter());
        let configured: BTreeSet<&str> = build
            .mcp_servers
            .iter()
            .map(|server| server.name.as_str())
            .collect();
        let sources_may_follow = own
            .mcp_servers
            .iter()
            .chain(where_mounted.mcp_servers.iter())
            .any(|server| !configured.contains(server.as_str()))
            || build
                .declared_tool_restriction
                .as_ref()
                .is_some_and(|restriction| !restriction.deferred_mcp_servers.is_empty());
        Some(Self {
            names,
            sources_may_follow,
        })
    }
}

/// What a member build found where it read its host's `ToolsNotPublished`
/// hold staged, as the member's provisioner keeps it for the release of
/// that hold. A build that found no such hold keeps nothing.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HeldBuildRead {
    /// The build left these tool names of its own gate to the release.
    Left(HeldBuildGate),
    /// The build's own gate names no tool: nothing is left to the release.
    NothingLeft,
}

/// What the release of a member's `ToolsNotPublished` hold finds of the
/// member's held build, read in one step with what the release does where
/// nothing is left to it.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HeldBuildGateAtRelease {
    /// A build left these names to this release, which judges them.
    Left(HeldBuildGate),
    /// The mob is waking the member, its hold stands staged, and the wake's
    /// build has not read the hold yet. Released now, that build would find
    /// no hold and judge its own gate before its host's tools exist: the
    /// release is refused, and the staged hold is left as it is.
    BuildNotRead,
    /// Nothing is left to judge. The hold staged for the member's next
    /// registration, if one was, has been cancelled: the release goes on.
    NothingLeft,
}

/// The gate a member's next build resolves, split into what that build
/// gates and the role entries it ignores as not mounted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemberGrantGate {
    /// What the build gates: the member's own gate and every role entry it
    /// installs. A role tool name and a role MCP server are gated from the
    /// moment they appear, so they are always here; a role family is here
    /// when the member mounts it. The unconfigured-servers mode is here when
    /// the member's own gate or its role's has it.
    pub gated: GrantGatedTools,
    /// The role families the member's switches and own gate leave off: no
    /// tool of theirs can appear within the build, so the build ignores
    /// them, never refusing for them.
    pub not_mounted: GrantGatedTools,
    /// The MCP servers the member's own profile configures that the gate
    /// does not name: while the unconfigured-servers mode is on, the only
    /// servers the gate does not gate.
    pub ungated_servers: BTreeSet<String>,
    /// Every MCP server the member's own profile configures: the servers its
    /// next build stages, a gated one only while a live grant of it covers
    /// the member when that build reads the grants.
    pub configured_servers: BTreeSet<String>,
}

impl MemberGrantGate {
    /// Every entry the gate names, gated or not mounted: what a grant to the
    /// member may target.
    #[must_use]
    pub fn named(&self) -> GrantGatedTools {
        let mut named = self.gated.clone();
        named.extend(&self.not_mounted);
        named
    }

    /// The gate of a member whose own tools are `own` and whose role's
    /// current tools are `role` (`None` when the role no longer resolves).
    #[must_use]
    pub(crate) fn resolve(own: &ToolConfig, role: Option<&ToolConfig>) -> Self {
        let mut gate = Self {
            gated: own.grant_gated.clone(),
            not_mounted: GrantGatedTools::default(),
            ungated_servers: BTreeSet::new(),
            configured_servers: own
                .mcp_servers
                .iter()
                .map(|server| server.name.clone())
                .collect(),
        };
        if let Some(role) = role {
            let entries = role.grant_gated.without(&own.grant_gated);
            for family in &entries.families {
                if family_switch(own, family) == Some(false) {
                    gate.not_mounted.families.insert(family.clone());
                } else {
                    gate.gated.families.insert(family.clone());
                }
            }
            for name in entries.tools.iter() {
                gate.gated.tools.insert(name.clone());
            }
            gate.gated
                .mcp_servers
                .extend(entries.mcp_servers.iter().cloned());
            gate.gated.unconfigured_mcp_servers |= entries.unconfigured_mcp_servers;
        }
        gate.ungated_servers = gate
            .configured_servers
            .iter()
            .filter(|server| !gate.gated.mcp_servers.contains(*server))
            .cloned()
            .collect();
        gate
    }
}

/// The member tool switch that mounts a built-in tool `family`, when a mob
/// profile has one: `None` for a family no switch of a mob profile mounts,
/// whose mounting the build decides.
pub(crate) fn family_switch(tools: &ToolConfig, family: &str) -> Option<bool> {
    match family {
        "shell" => Some(tools.shell),
        "memory" => Some(tools.memory),
        "workgraph" => Some(tools.workgraph),
        "schedule" => Some(tools.schedule),
        "image_generation" => Some(tools.image_generation),
        // Unset is `None`: the build decides whether the family mounts.
        "web_search" => tools.web_search,
        "comms" => Some(tools.comms),
        "tasks" | "utility" => Some(tools.builtins),
        _ => None,
    }
}

/// The own gate of `identity`'s member in the mob `definition` when the
/// identity is a store-owned identity declared with its role's named profile
/// ([`DesiredProfileSource::Definition`]): such a member is built from its
/// role's definition, as a worker of the role is, so its own gate is its
/// role's current gate, less the families its declaration's category
/// overrides switch off. `None` for any other member (no identity intent, an
/// absent or unreadable one, one declared with an exact profile of its own,
/// one whose material was sealed before it recorded its profile source
/// ([`DesiredProfileSource::Unrecorded`]), or one of another role): its own
/// gate is the gate of the profile its build runs on, and its role's gate
/// joins as role entries.
///
/// # Errors
/// The identity store's or the realm profile store's failure to read.
pub(crate) async fn identity_role_gate(
    identity_store: &dyn crate::store::MobIdentityStore,
    definition: &MobDefinition,
    realm_profile_store: Option<&Arc<dyn crate::store::RealmProfileStore>>,
    identity: &AgentIdentity,
    role: &ProfileName,
) -> Result<Option<GrantGatedTools>, MobError> {
    let IdentityStoredObservation::Valid(record) = identity_store
        .observe_identity_intent(&definition.id, identity)
        .await
        .map_err(MobError::from)?
    else {
        return Ok(None);
    };
    let IdentityIntent::Present { member, .. } = &record.intent else {
        return Ok(None);
    };
    let material = &member.material;
    if material.profile_source != DesiredProfileSource::Definition || &material.profile_name != role
    {
        return Ok(None);
    }
    let Some(role_profile) =
        crate::build::current_role_profile(definition, role, realm_profile_store).await?
    else {
        return Ok(None);
    };
    let mut gate = role_profile.tools.grant_gated;
    super::spec_compiler::drop_disabled_families(
        &mut gate,
        material.overlay.tool_category_overrides,
    );
    Ok(Some(gate))
}

/// `profile` as `identity`'s build runs on it: with its role's current gate
/// as its own gate when [`identity_role_gate`] answers one, else as it is.
///
/// # Errors
/// As [`identity_role_gate`].
pub(crate) async fn member_build_profile<'a>(
    identity_store: &dyn crate::store::MobIdentityStore,
    definition: &MobDefinition,
    realm_profile_store: Option<&Arc<dyn crate::store::RealmProfileStore>>,
    identity: &AgentIdentity,
    role: &ProfileName,
    profile: &'a Profile,
) -> Result<Cow<'a, Profile>, MobError> {
    Ok(
        match identity_role_gate(
            identity_store,
            definition,
            realm_profile_store,
            identity,
            role,
        )
        .await?
        {
            Some(gate) => {
                let mut built = profile.clone();
                built.tools.grant_gated = gate;
                Cow::Owned(built)
            }
            None => Cow::Borrowed(profile),
        },
    )
}

impl super::MobHandle {
    /// Issue a scoped tool grant to `identity`'s member in this mob's live
    /// incarnation, decided against the live roster when it commits: the
    /// mob's actor checks that the identity is in the roster and bound to a
    /// member, then the runtime's grant service writes the grant, in the
    /// actor's command order with the retirement, identity-entry end and
    /// reset that end an identity's grants. A grant therefore never outlives
    /// a retirement whose roster read came before it: either the grant
    /// commits first and the retirement's end revokes it, or it is refused.
    /// With `serving`, the session serving the identity here, the grant's
    /// deadline is armed for that session once the grant is issued.
    ///
    /// # Errors
    /// [`MemberToolGrantError::Mob`] with [`MobError::MemberNotFound`] for an
    /// identity outside the roster or no longer bound to a member (the
    /// refusal [`Self::member_grant_gate`] gives an unknown identity), the
    /// mob's other refusals, [`MemberToolGrantError::Grant`] for the grant
    /// service's, and [`MemberToolGrantError::NoRuntime`] for a mob without a
    /// runtime.
    #[cfg(feature = "runtime-adapter")]
    pub async fn grant_member_tool(
        &self,
        identity: &AgentIdentity,
        grant: MemberToolGrant,
        serving: Option<&meerkat_core::types::SessionId>,
    ) -> Result<meerkat_runtime::tool_grant::StoredToolGrant, MemberToolGrantError> {
        let issued = self
            .send_actor_command(|reply_tx| super::state::MobCommand::GrantMemberTool {
                identity: identity.clone(),
                grant: Box::new(grant),
                reply_tx,
            })
            .await
            .map_err(MemberToolGrantError::Mob)??;
        // Armed once the actor's command has returned: arming waits on the
        // runtime only, never on the actor.
        if let Some(runtime) = self.runtime_adapter.as_ref() {
            runtime
                .arm_tool_grant_deadline(&issued.record.subject, serving, issued.expires_at_ms)
                .await;
        }
        Ok(issued)
    }

    /// The tool grant gate `identity`'s next build resolves: the union of
    /// its own gate (the profile its build runs on: its spawn-time profile,
    /// else its role's current definition; for a store-owned identity
    /// declared with its role's named profile, its role's current gate) and
    /// its role's current gate, split into what the build gates and the role
    /// families it ignores as not mounted. A member placed on another host
    /// carries no gate (its placement refuses one), so it answers the empty
    /// gate. Nothing is woken and nothing is stored.
    ///
    /// # Errors
    /// [`MobError::MemberNotFound`] for an identity outside the roster, and
    /// the identity store's or the realm profile store's failure to read.
    pub async fn member_grant_gate(
        &self,
        identity: &AgentIdentity,
    ) -> Result<MemberGrantGate, MobError> {
        let (role, spawn_profile) = {
            let roster = self.roster.read().await;
            let entry = roster
                .get(identity)
                .ok_or_else(|| MobError::MemberNotFound(identity.clone()))?;
            (entry.role.clone(), entry.effective_profile_override.clone())
        };
        let placed = self
            .machine_state_watch_rx
            .borrow()
            .member_placement
            .contains_key(&crate::machines::mob_machine::AgentIdentity::from_domain(
                identity,
            ));
        if placed {
            return Ok(MemberGrantGate::default());
        }
        let role_profile = crate::build::current_role_profile(
            &self.definition,
            &role,
            self.realm_profile_store.as_ref(),
        )
        .await?;
        let own = match (&spawn_profile, &role_profile) {
            (Some(profile), _) | (None, Some(profile)) => profile,
            (None, None) => return Ok(MemberGrantGate::default()),
        };
        let own = member_build_profile(
            self.identity.as_ref(),
            &self.definition,
            self.realm_profile_store.as_ref(),
            identity,
            &role,
            own,
        )
        .await?;
        Ok(MemberGrantGate::resolve(
            &own.tools,
            role_profile.as_ref().map(|profile| &profile.tools),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stdio(name: &str) -> meerkat_core::McpServerConfig {
        meerkat_core::McpServerConfig::stdio(
            name,
            format!("{name}-server"),
            Vec::new(),
            std::collections::HashMap::new(),
        )
    }

    /// A member's gate joins its own gate with its role's current gate: a
    /// role server and the role's unconfigured-servers mode are gated from
    /// the moment they appear; the servers the member's own profile
    /// configures are its configured servers, and those its gate does not
    /// name are its ungated servers, which the mode leaves open; a role
    /// family its switches leave off is not mounted.
    #[test]
    fn a_member_gate_joins_role_servers_and_the_mode_and_lists_its_ungated_servers() {
        let own = ToolConfig {
            shell: false,
            mcp_servers: vec![stdio("calendar"), stdio("tickets")],
            grant_gated: GrantGatedTools::default().with_mcp_server("tickets"),
            ..ToolConfig::default()
        };
        let role = ToolConfig {
            grant_gated: GrantGatedTools::default()
                .with_family("shell")
                .with_mcp_server("mail")
                .with_unconfigured_mcp_servers(),
            ..ToolConfig::default()
        };
        let gate = MemberGrantGate::resolve(&own, Some(&role));
        assert_eq!(
            gate.gated,
            GrantGatedTools::default()
                .with_mcp_server("mail")
                .with_mcp_server("tickets")
                .with_unconfigured_mcp_servers()
        );
        assert_eq!(
            gate.not_mounted,
            GrantGatedTools::default().with_family("shell")
        );
        assert_eq!(
            gate.ungated_servers,
            BTreeSet::from(["calendar".to_string()])
        );
        assert_eq!(
            gate.configured_servers,
            BTreeSet::from(["calendar".to_string(), "tickets".to_string()])
        );
        let named = gate.named();
        assert!(named.gates_mcp_server("drive", &gate.ungated_servers));
        assert!(named.gates_mcp_server("tickets", &gate.ungated_servers));
        assert!(!named.gates_mcp_server("calendar", &gate.ungated_servers));

        let alone = MemberGrantGate::resolve(&own, None);
        assert_eq!(
            alone.gated,
            GrantGatedTools::default().with_mcp_server("tickets")
        );
        assert!(
            !alone
                .named()
                .gates_mcp_server("drive", &alone.ungated_servers),
            "without the mode an unnamed server is not gated"
        );
    }

    /// A member build held for unpublished tools leaves the tool names of
    /// its own gate to the release of its hold: they move to the entries
    /// the gate installs where the build mounts the tool, beside the role's,
    /// and are what the release judges. The families and the servers of the
    /// own gate stay own entries, and the own gate stays named.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn a_held_build_leaves_the_tool_names_of_its_own_gate_to_the_release() {
        use meerkat_core::types::ToolName;
        let mut build = meerkat_core::service::SessionBuildOptions {
            grant_gated_tools: Some(
                GrantGatedTools::default()
                    .with_family("shell")
                    .with_tool("notes_lookup")
                    .with_tool("deploy")
                    .with_mcp_server("tickets"),
            ),
            grant_gated_tools_where_mounted: Some(
                GrantGatedTools::default().with_tool("role_tool"),
            ),
            mcp_servers: vec![stdio("tickets")],
            ..Default::default()
        };

        let left = HeldBuildGate::leave_to_the_release(&mut build);

        assert_eq!(
            left,
            Some(HeldBuildGate {
                names: BTreeSet::from([ToolName::from("deploy"), ToolName::from("notes_lookup")]),
                sources_may_follow: false,
            }),
            "the release judges the own gate's tool names, and the one gated server is \
             configured"
        );
        assert_eq!(
            build.grant_gated_tools,
            Some(
                GrantGatedTools::default()
                    .with_family("shell")
                    .with_mcp_server("tickets")
            ),
            "the own gate keeps its families and servers, and stays named"
        );
        assert_eq!(
            build.grant_gated_tools_where_mounted,
            Some(
                GrantGatedTools::default()
                    .with_tool("role_tool")
                    .with_tool("deploy")
                    .with_tool("notes_lookup")
            ),
            "the names are installed where the build mounts the tool, beside the role's"
        );
    }

    /// A held build whose own gate names no tool leaves nothing to the
    /// release, and nothing of it moves: one with no gate, one with the
    /// empty gate, and one that gates families and servers only.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn a_held_build_whose_own_gate_names_no_tool_leaves_nothing_to_the_release() {
        for own in [
            None,
            Some(GrantGatedTools::default()),
            Some(
                GrantGatedTools::default()
                    .with_family("shell")
                    .with_mcp_server("tickets"),
            ),
        ] {
            let mut build = meerkat_core::service::SessionBuildOptions {
                grant_gated_tools: own.clone(),
                ..Default::default()
            };
            assert_eq!(
                HeldBuildGate::leave_to_the_release(&mut build),
                None,
                "{own:?}"
            );
            assert_eq!(build.grant_gated_tools, own);
            assert_eq!(build.grant_gated_tools_where_mounted, None, "{own:?}");
        }
    }

    /// What a held build leaves says whether a tool source the build names
    /// may still provide a tool after it, as the build's own rule reads it:
    /// an MCP server the gate gates, own or role, that the build does not
    /// configure, and a declared MCP server that maps no tool names.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn a_held_build_says_whether_a_tool_source_it_names_may_follow() {
        let held = |build: &mut meerkat_core::service::SessionBuildOptions| {
            HeldBuildGate::leave_to_the_release(build).map(|left| left.sources_may_follow)
        };
        let gated = || meerkat_core::service::SessionBuildOptions {
            grant_gated_tools: Some(GrantGatedTools::default().with_tool("notes_lookup")),
            ..Default::default()
        };

        assert_eq!(held(&mut gated()), Some(false), "no source is named");

        let mut own_server = gated();
        own_server.grant_gated_tools = Some(
            GrantGatedTools::default()
                .with_tool("notes_lookup")
                .with_mcp_server("drive"),
        );
        assert_eq!(
            held(&mut own_server),
            Some(true),
            "a gated server the build does not configure"
        );
        let mut configured = gated();
        configured.grant_gated_tools = Some(
            GrantGatedTools::default()
                .with_tool("notes_lookup")
                .with_mcp_server("drive"),
        );
        configured.mcp_servers = vec![stdio("drive")];
        assert_eq!(
            held(&mut configured),
            Some(false),
            "a gated server the build configures"
        );

        let mut role_server = gated();
        role_server.grant_gated_tools_where_mounted =
            Some(GrantGatedTools::default().with_mcp_server("mail"));
        assert_eq!(
            held(&mut role_server),
            Some(true),
            "a role's gated server the build does not configure"
        );

        let mut deferred = gated();
        deferred.declared_tool_restriction = Some(meerkat_core::ops::DeclaredToolRestriction {
            declared_by: "worker".to_string(),
            enabled_families: Vec::new(),
            read_only: false,
            deny: meerkat_core::types::ToolNameSet::new(),
            vocabulary: std::collections::BTreeMap::new(),
            deferred_mcp_servers: BTreeSet::from(["drive".to_string()]),
        });
        assert_eq!(
            held(&mut deferred),
            Some(true),
            "a declared MCP server that maps no tool names"
        );
    }
}
