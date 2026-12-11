//! Shared surface/runtime metadata contracts.
//!
//! Surface metadata is caller-owned annotation used for filtering and UI
//! projection. It is never semantic authority. Meerkat-owned labels and
//! metadata keys are reserved so public callers cannot spoof runtime facts.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Label prefix reserved for Meerkat-owned runtime facts.
pub const MEERKAT_METADATA_PREFIX: &str = "meerkat.";

/// Bare Meerkat namespace token (the prefix without the trailing dot).
const MEERKAT_NAMESPACE_TOKEN: &str = "meerkat";

/// Mob discovery labels that are stamped by the mob runtime.
pub const RESERVED_MOB_LABEL_KEYS: [&str; 4] = ["mob_id", "role", "meerkat_id", "agent_identity"];

/// The label keys a mob stamps on its member's build: the four
/// [`RESERVED_MOB_LABEL_KEYS`] and `profile_name`.
///
/// On a member's build the mob runtime writes each of them from the member's
/// own typed binding ([`crate::MobMemberBinding`]), over any label of the same
/// key the member's creator passed, so there they name the member being
/// built and nothing else. They are a mob's to state: a door that builds a
/// session from a spec its writer chose (a schedule's create spec) takes
/// none of them ([`is_stamped_mob_member_label_key`]).
pub const STAMPED_MOB_MEMBER_LABEL_KEYS: [&str; 5] = [
    "mob_id",
    "role",
    "profile_name",
    "meerkat_id",
    "agent_identity",
];

/// Whether `key` is one of the [`STAMPED_MOB_MEMBER_LABEL_KEYS`], without
/// regard to letter case (label keys are judged case-insensitively, as
/// [`ReservedMetadataKey::classify`] judges them).
#[must_use]
pub fn is_stamped_mob_member_label_key(key: &str) -> bool {
    let normalized = key.to_ascii_lowercase();
    STAMPED_MOB_MEMBER_LABEL_KEYS.contains(&normalized.as_str())
}

/// Typed classification of *why* a metadata key is reserved for Meerkat.
///
/// This is the single owner of the reserved-key-space distinction. It replaces
/// the prior scattered shape — a `key == "meerkat" || key.starts_with("meerkat.")`
/// namespace test in [`is_reserved_meerkat_metadata_key`], a literal
/// [`RESERVED_MOB_LABEL_KEYS`] membership test, and the
/// `matches!(key, SESSION_*_KEY | …)` list in
/// `session::is_session_authority_metadata_key` — with one typed classifier.
///
/// Callers still parse at their own boundary (label vs app-context vs
/// authority), but the *classification* of a key is decided once, here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservedMetadataKey {
    /// The bare `meerkat` token or any `meerkat.`-prefixed key. Reserved so
    /// callers cannot spoof Meerkat-owned runtime facts.
    MeerkatNamespace,
    /// A mob discovery label (`mob_id`/`role`/`meerkat_id`/`agent_identity`)
    /// stamped by the mob runtime.
    MobDiscoveryLabel,
    /// A canonical session-authority metadata key (the `session_*` state keys
    /// owned by generated authority).
    SessionAuthority,
}

impl ReservedMetadataKey {
    /// Classify a metadata key, returning the reason it is reserved (or `None`
    /// when the key is caller-owned).
    ///
    /// The Meerkat namespace and mob-label checks are case-insensitive (the
    /// public surface treats label keys case-insensitively). The
    /// session-authority keys are exact, case-sensitive constants.
    #[must_use]
    pub fn classify(key: &str) -> Option<Self> {
        if Self::is_session_authority(key) {
            return Some(Self::SessionAuthority);
        }
        let normalized = key.to_ascii_lowercase();
        if normalized == MEERKAT_NAMESPACE_TOKEN || normalized.starts_with(MEERKAT_METADATA_PREFIX)
        {
            return Some(Self::MeerkatNamespace);
        }
        if RESERVED_MOB_LABEL_KEYS.contains(&normalized.as_str()) {
            return Some(Self::MobDiscoveryLabel);
        }
        None
    }

    /// Whether `key` is one of the canonical session-authority state keys.
    #[must_use]
    pub fn is_session_authority(key: &str) -> bool {
        matches!(
            key,
            crate::session::SESSION_METADATA_KEY
                | crate::session::SESSION_BUILD_STATE_KEY
                // Frozen 0.8.10 import input. It remains reserved so callers
                // cannot spoof released state, but it has no live-session API.
                | "session_system_context_state"
                | crate::session::SESSION_DEFERRED_TURN_STATE_KEY
                | crate::session::SESSION_INSTRUCTION_STATE_KEY
                | crate::session::SESSION_GUIDANCE_STATE_KEY
                | crate::session::SESSION_RUN_CURSOR_KEY
                | crate::session::SESSION_PENDING_CALLBACK_BATCH_KEY
                | crate::session::SESSION_TOOL_VISIBILITY_STATE_KEY
                | crate::session::SESSION_LIFECYCLE_TERMINAL_KEY
                | crate::session::SESSION_TRANSCRIPT_HISTORY_STATE_KEY
                | crate::memory::SESSION_COMPACTION_PROJECTION_INTENTS_KEY
                | crate::SESSION_REALTIME_TRANSCRIPT_STATE_KEY
        ) || crate::session::is_released_checkpoint_metadata_key(key)
    }

    /// Whether this classification belongs to the Meerkat namespace
    /// (`meerkat`/`meerkat.*`) — the subset enforced for app-context keys.
    #[must_use]
    pub fn is_meerkat_namespace(self) -> bool {
        matches!(self, Self::MeerkatNamespace)
    }
}

/// Opaque caller-owned metadata shared across public surfaces.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub struct SurfaceMetadata {
    /// Caller-owned labels for filtering and projection.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    /// Caller-owned opaque application context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_context: Option<serde_json::Value>,
}

impl SurfaceMetadata {
    /// Build metadata from the existing optional create-surface fields.
    #[must_use]
    pub fn from_optional_parts(
        labels: Option<BTreeMap<String, String>>,
        app_context: Option<serde_json::Value>,
    ) -> Self {
        Self {
            labels: labels.unwrap_or_default(),
            app_context,
        }
    }

    /// Return whether this metadata is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.labels.is_empty() && self.app_context.is_none()
    }

    /// Validate caller-supplied metadata against Meerkat-owned keys.
    pub fn validate_public(&self) -> Result<(), SurfaceMetadataError> {
        validate_public_labels(Some(&self.labels))?;
        validate_public_app_context(self.app_context.as_ref())
    }
}

/// Runtime-carried metadata projection.
///
/// This type intentionally wraps surface metadata instead of adding semantic
/// meaning. Runtime-owned facts belong in typed runtime state, not in labels.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub struct RuntimeMetadata {
    #[serde(default, skip_serializing_if = "SurfaceMetadata::is_empty")]
    pub surface: SurfaceMetadata,
}

impl RuntimeMetadata {
    /// Build a runtime projection from caller-owned surface metadata.
    #[must_use]
    pub fn from_surface(surface: SurfaceMetadata) -> Self {
        Self { surface }
    }

    /// Return whether this runtime projection carries no caller-owned metadata.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.surface.is_empty()
    }
}

impl From<SurfaceMetadata> for RuntimeMetadata {
    fn from(surface: SurfaceMetadata) -> Self {
        Self::from_surface(surface)
    }
}

/// Metadata validation failures for public surfaces.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SurfaceMetadataError {
    /// A caller attempted to set a Meerkat-owned label key.
    #[error("metadata label key '{key}' is reserved for Meerkat-owned runtime facts")]
    ReservedLabelKey { key: String },
    /// A caller attempted to set a Meerkat-owned top-level app-context key.
    #[error("app_context key '{key}' is reserved for Meerkat-owned runtime facts")]
    ReservedAppContextKey { key: String },
}

/// Check whether a metadata/app-context key is reserved for Meerkat-owned
/// facts (the `meerkat`/`meerkat.*` namespace).
#[must_use]
pub fn is_reserved_meerkat_metadata_key(key: &str) -> bool {
    ReservedMetadataKey::classify(key).is_some_and(ReservedMetadataKey::is_meerkat_namespace)
}

/// Check whether a label key is reserved for Meerkat-owned facts (the Meerkat
/// namespace or a mob discovery label).
#[must_use]
pub fn is_reserved_meerkat_label_key(key: &str) -> bool {
    matches!(
        ReservedMetadataKey::classify(key),
        Some(ReservedMetadataKey::MeerkatNamespace | ReservedMetadataKey::MobDiscoveryLabel)
    )
}

/// Validate caller-supplied labels.
pub fn validate_public_labels(
    labels: Option<&BTreeMap<String, String>>,
) -> Result<(), SurfaceMetadataError> {
    let Some(labels) = labels else {
        return Ok(());
    };

    for key in labels.keys() {
        if is_reserved_meerkat_label_key(key) {
            return Err(SurfaceMetadataError::ReservedLabelKey { key: key.clone() });
        }
    }

    Ok(())
}

/// Validate top-level caller-supplied app context keys.
pub fn validate_public_app_context(
    app_context: Option<&serde_json::Value>,
) -> Result<(), SurfaceMetadataError> {
    let Some(serde_json::Value::Object(map)) = app_context else {
        return Ok(());
    };

    for key in map.keys() {
        if is_reserved_meerkat_metadata_key(key) {
            return Err(SurfaceMetadataError::ReservedAppContextKey { key: key.clone() });
        }
    }

    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn surface_metadata_omits_empty_fields() {
        let encoded = serde_json::to_value(SurfaceMetadata::default()).unwrap();
        assert_eq!(encoded, json!({}));
    }

    #[test]
    fn surface_metadata_round_trips_existing_labels_and_app_context_shape() {
        let metadata = SurfaceMetadata::from_optional_parts(
            Some(BTreeMap::from([(
                "client.thread_id".into(),
                "thread-1".into(),
            )])),
            Some(json!({"client_ref": {"view": "compact"}})),
        );

        let encoded = serde_json::to_value(&metadata).unwrap();
        assert_eq!(
            encoded,
            json!({
                "labels": { "client.thread_id": "thread-1" },
                "app_context": { "client_ref": { "view": "compact" } }
            })
        );
        assert_eq!(
            serde_json::from_value::<SurfaceMetadata>(encoded).unwrap(),
            metadata
        );
    }

    #[test]
    fn public_validation_rejects_meerkat_owned_label_keys() {
        for key in [
            "mob_id",
            "role",
            "meerkat_id",
            "agent_identity",
            "meerkat.runtime_id",
            "Meerkat.Runtime_Id",
            "ROLE",
        ] {
            let metadata = SurfaceMetadata::from_optional_parts(
                Some(BTreeMap::from([(key.to_string(), "spoof".to_string())])),
                None,
            );
            assert!(matches!(
                metadata.validate_public(),
                Err(SurfaceMetadataError::ReservedLabelKey { .. })
            ));
        }
    }

    #[test]
    fn public_validation_rejects_meerkat_owned_app_context_keys() {
        let metadata = SurfaceMetadata::from_optional_parts(
            None,
            Some(json!({
                "Meerkat.Runtime_Id": "spoof",
                "client_ref": "ok"
            })),
        );

        assert!(matches!(
            metadata.validate_public(),
            Err(SurfaceMetadataError::ReservedAppContextKey { .. })
        ));
    }

    #[test]
    fn reserved_metadata_key_classifies_each_reserved_space() {
        assert_eq!(
            ReservedMetadataKey::classify("meerkat"),
            Some(ReservedMetadataKey::MeerkatNamespace)
        );
        assert_eq!(
            ReservedMetadataKey::classify("Meerkat.Runtime_Id"),
            Some(ReservedMetadataKey::MeerkatNamespace)
        );
        assert_eq!(
            ReservedMetadataKey::classify("mob_id"),
            Some(ReservedMetadataKey::MobDiscoveryLabel)
        );
        assert_eq!(
            ReservedMetadataKey::classify("agent_identity"),
            Some(ReservedMetadataKey::MobDiscoveryLabel)
        );
        assert_eq!(
            ReservedMetadataKey::classify(crate::session::SESSION_BUILD_STATE_KEY),
            Some(ReservedMetadataKey::SessionAuthority)
        );
        assert_eq!(
            ReservedMetadataKey::classify(crate::SESSION_REALTIME_TRANSCRIPT_STATE_KEY),
            Some(ReservedMetadataKey::SessionAuthority)
        );
        assert_eq!(
            ReservedMetadataKey::classify(crate::memory::SESSION_COMPACTION_PROJECTION_INTENTS_KEY),
            Some(ReservedMetadataKey::SessionAuthority)
        );
        assert_eq!(ReservedMetadataKey::classify("client.thread_id"), None);
    }

    #[test]
    fn reserved_key_helpers_delegate_to_classifier() {
        assert!(is_reserved_meerkat_metadata_key("meerkat.runtime_id"));
        // Mob labels are NOT meerkat-namespace; they are only reserved as labels.
        assert!(!is_reserved_meerkat_metadata_key("mob_id"));
        assert!(is_reserved_meerkat_label_key("mob_id"));
        assert!(is_reserved_meerkat_label_key("agent_identity"));
        assert!(is_reserved_meerkat_label_key("meerkat.foo"));
        assert!(!is_reserved_meerkat_label_key("client.thread_id"));
    }

    /// The keys a mob stamps on its member's build are the four reserved mob
    /// label keys and `profile_name`, each once, judged without regard to
    /// letter case. The fifth key is no reserved public label: the public
    /// label rule takes it, and a door that takes none of the stamped keys
    /// asks [`is_stamped_mob_member_label_key`].
    #[test]
    fn the_stamped_member_keys_are_the_reserved_mob_keys_and_the_profile_name() {
        use std::collections::BTreeSet;

        let stamped: BTreeSet<&str> = STAMPED_MOB_MEMBER_LABEL_KEYS.into_iter().collect();
        let mut expected: BTreeSet<&str> = RESERVED_MOB_LABEL_KEYS.into_iter().collect();
        expected.insert("profile_name");
        assert_eq!(stamped, expected);
        assert_eq!(
            stamped.len(),
            STAMPED_MOB_MEMBER_LABEL_KEYS.len(),
            "no key is listed twice"
        );

        for key in STAMPED_MOB_MEMBER_LABEL_KEYS {
            assert!(is_stamped_mob_member_label_key(key), "{key}");
            assert!(
                is_stamped_mob_member_label_key(&key.to_ascii_uppercase()),
                "{key} in upper case"
            );
        }
        assert!(is_stamped_mob_member_label_key("Profile_Name"));
        assert!(!is_stamped_mob_member_label_key("team"));
        assert!(!is_stamped_mob_member_label_key("meerkat.runtime_id"));

        assert!(
            !is_reserved_meerkat_label_key("profile_name"),
            "the public label rule takes the fifth key"
        );
        assert_eq!(ReservedMetadataKey::classify("profile_name"), None);
    }
}
