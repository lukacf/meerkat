//! What a host of this crate does not place on a member host yet.
//!
//! A member placed on another host is built there from its portable spec.
//! Where its profile gives the mob tools (`tools.mob`), Core builds it with
//! the mob's operator tools, and nothing of this host bounds what such a
//! member may spawn or manage from there: a local member's bound has no
//! carrier to a member host yet. A member placed elsewhere is meant to
//! differ from a local one as little as it can, and how its mob tools reach
//! the mob they act on is still to be designed. Until it is, a host of this
//! crate places no member whose profile gives the mob tools: a refusal that
//! can be lifted later breaks nobody, and a wide default that has to be
//! narrowed later would.
//!
//! Core's placed spawn shows the profile it resolved (the definition's
//! inline profile, the realm profile its role names, or the spawn's own
//! override profile, with the spawn's tool category overrides applied) to
//! its spawn customizers before it compiles or sends anything
//! ([`SpawnMemberCustomizer::check_placed_profile`]), on every placed spawn
//! and respawn (a respawn before it retires anything), and the revival of a
//! placed member shows the profile its stored spec carries. The guard
//! refuses a profile whose `tools.mob` is on, whichever of them asks
//! ([`PlacedMemberRefusal::MobTools`]). It holds no state, so it sits in the
//! spawn customizers of every mob a launch builds and in the agent mob
//! tools' child customizer, for every mob an agent creates.

use std::sync::Arc;

use meerkat_mob::{
    MobError, Profile, ProfileName, SpawnCustomizationContext, SpawnMemberCustomizer,
    SpawnMemberSpec,
};

#[cfg(test)]
mod tests;

/// Why a host of this crate does not place a member on a member host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlacedMemberRefusal {
    /// The profile the placed spawn resolved gives the mob tools
    /// (`tools.mob`). `profile` is the profile the spawn asked for.
    MobTools { profile: ProfileName },
}

impl PlacedMemberRefusal {
    /// The refusal's kind: the word a caller can look for in the refusal's
    /// text, which is all a placed spawn's refusal reaches its caller as.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::MobTools { .. } => "placed_member_mob_tools_unsupported",
        }
    }
}

impl std::fmt::Display for PlacedMemberRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MobTools { profile } => write!(
                f,
                "{}: profile '{profile}' gives its members the mob tools (tools.mob), and a \
                 member with the mob tools is not placed on a member host yet; place the \
                 member under a profile without tools.mob, or leave it on this host",
                self.kind()
            ),
        }
    }
}

/// The spawn customizer [`PlacedMobToolsGuard::customizer`] builds.
pub(crate) struct PlacedMobToolsGuard;

impl PlacedMobToolsGuard {
    /// The guard, as a spawn customizer.
    pub(crate) fn customizer() -> Arc<dyn SpawnMemberCustomizer> {
        Arc::new(Self)
    }

    /// The refusal of a placed spawn that asked for `requested` and resolved
    /// `profile`, where that profile gives the mob tools.
    fn refusal(requested: &ProfileName, profile: &Profile) -> Option<PlacedMemberRefusal> {
        profile.tools.mob.then(|| PlacedMemberRefusal::MobTools {
            profile: requested.clone(),
        })
    }
}

impl SpawnMemberCustomizer for PlacedMobToolsGuard {
    fn customize_spawn(
        &self,
        _ctx: &SpawnCustomizationContext,
        _spec: &mut SpawnMemberSpec,
    ) -> Result<(), MobError> {
        Ok(())
    }

    fn check_placed_profile(
        &self,
        ctx: &SpawnCustomizationContext,
        profile: &Profile,
    ) -> Result<(), MobError> {
        match Self::refusal(&ctx.requested_profile, profile) {
            Some(refusal) => Err(MobError::WiringError(refusal.to_string())),
            None => Ok(()),
        }
    }
}
