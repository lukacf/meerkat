//! meerkat-skills — Skill loading, resolution, and injection for Meerkat.
//!
//! Provides `DefaultSkillEngine`, skill sources (filesystem, embedded, memory),
//! frontmatter parsing, reference resolution, and content rendering.

// On wasm32, use tokio_with_wasm as a drop-in replacement for tokio.
#[cfg(target_arch = "wasm32")]
pub mod tokio {
    pub use meerkat_core::time_compat::wasm as time;
    pub use meerkat_core::tokio::spawn;
    pub use meerkat_core::tokio::task;
    pub use tokio_with_wasm::alias::*;
}

pub mod engine;
pub mod parser;
pub mod registration;
pub mod renderer;
pub mod resolve;
pub mod resolver;
#[cfg(not(target_arch = "wasm32"))]
mod resource_declarations;
pub mod source;

pub use engine::DefaultSkillEngine;
pub use registration::{SkillRegistration, collect_registered_skills};
#[allow(deprecated)] // deprecated ambient wrapper stays exported through its window
pub use resolve::{
    SkillHostBoundary, UntrustedPaths, resolve_repositories, resolve_repositories_with_roots,
    resolve_repositories_with_roots_trusting,
};
#[cfg(not(target_arch = "wasm32"))]
pub use resource_declarations::{
    RefusedSkillResourceDeclaration, SkillResourceGrants, SkillResourceRefusal,
    validate_skill_resources,
};
pub use source::{CompositeSkillSource, EmbeddedSkillSource, InMemorySkillSource, NamedSource};
#[cfg(not(target_arch = "wasm32"))]
pub use source::{
    FilesystemSkillSource, SharedSkillDocument, SharedSkillDocumentError,
    SharedSkillDocumentRefusal,
};
#[cfg(not(target_arch = "wasm32"))]
pub use source::{
    StdioSkillLaunch, StdioSkillOutput, StdioSkillRunner, TrustedHostStdioSkillRunner,
};

/// Retain this owner's capability registration in optimized archive linking.
#[doc(hidden)]
#[inline(never)]
pub fn link_embedded_registrations() {}

pub const SKILLS_CAPABILITY_DISABLED_DESCRIPTION: &str = "config.skills.enabled is false";

pub fn skills_capability_enabled(config: &meerkat_core::Config) -> bool {
    config.skills.enabled
}

pub const SKILLS_CAPABILITY_POLICY: meerkat_capabilities::FeatureCapabilityPolicy =
    meerkat_capabilities::FeatureCapabilityPolicy::new(
        skills_capability_enabled,
        SKILLS_CAPABILITY_DISABLED_DESCRIPTION,
    );

pub const fn skills_capability_policy() -> meerkat_capabilities::FeatureCapabilityPolicy {
    SKILLS_CAPABILITY_POLICY
}

#[cfg(feature = "capability")]
inventory::submit! {
    meerkat_capabilities::CapabilityRegistration {
        id: meerkat_capabilities::CapabilityId::Skills,
        description: "Skill loading, resolution, and injection",
        scope: meerkat_capabilities::CapabilityScope::Universal,
        requires_feature: Some("skills"),
        prerequisites: &[],
        status_resolver: Some(|config| {
            let policy = crate::skills_capability_policy();
            if policy.is_enabled(config) {
                meerkat_capabilities::CapabilityStatus::Available
            } else {
                meerkat_capabilities::CapabilityStatus::DisabledByPolicy {
                    description: policy.disabled_description().into(),
                }
            }
        }),
    }
}
