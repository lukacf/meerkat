//! Skills configuration types.
//!
//! Defines `SkillsConfig` and repository configuration vocabulary for skill
//! sources. Realm configuration owns composition; repository I/O and
//! resolution live in `meerkat-skills`.

use serde::{Deserialize, Serialize};
use std::{fmt::Write as _, hash::Hasher};

use crate::skills::{
    SkillAlias, SkillError, SkillKey, SkillKeyRemap, SourceHealthThresholds, SourceIdentityLineage,
    SourceIdentityRecord, SourceIdentityRegistry, SourceIdentityStatus, SourceTransportKind,
    SourceUuid,
};

// ---------------------------------------------------------------------------
// SkillsConfig
// ---------------------------------------------------------------------------

/// Complete skills configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillsConfig {
    /// Whether skills are enabled.
    pub enabled: bool,
    /// Maximum injection content size in bytes.
    pub max_injection_bytes: usize,
    /// Inventory mode threshold. When total skill count <= this value,
    /// the system prompt uses flat skill listing. When > this value,
    /// it uses collection summary mode. Default: 12.
    pub inventory_threshold: usize,
    /// Skill repository configurations (precedence = order).
    #[serde(default)]
    pub repositories: Vec<SkillRepositoryConfig>,
    /// Health classification thresholds for source state transitions.
    #[serde(default)]
    pub health_thresholds: SourceHealthThresholds,
    /// Source identity governance overlays (lineage/remaps/aliases).
    #[serde(default)]
    pub identity: SkillsIdentityConfig,
    /// The skill resources the host declares for the skill resource tools
    /// (`[skills.resources]`). It declares nothing unless the document
    /// states it, and is skipped when it declares nothing, so a document
    /// without it keeps its bytes.
    #[serde(default, skip_serializing_if = "SkillResourcesConfig::is_empty")]
    pub resources: SkillResourcesConfig,
}

impl Default for SkillsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_injection_bytes: 32 * 1024,
            inventory_threshold: 12,
            repositories: Vec::new(),
            health_thresholds: SourceHealthThresholds::default(),
            identity: SkillsIdentityConfig::default(),
            resources: SkillResourcesConfig::default(),
        }
    }
}

// ---------------------------------------------------------------------------
// Skill resources
// ---------------------------------------------------------------------------

/// The skill resources a host declares for the skill resource tools
/// (`[skills.resources]`).
///
/// A skill is named by its key, in the form the tools take and the skill
/// listings show: the source id and the skill name. The section is a host's
/// declaration: it states which Markdown files a filesystem skill source
/// serves, and nothing a skill or a session says adds to it. A document
/// that does not state it declares nothing.
///
/// ```toml
/// [skills.resources]
/// skills = [
///     { source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f", skill_name = "release-notes" },
/// ]
///
/// [[skills.resources.shared_documents]]
/// plugin_root = "/opt/plugins/team"
/// document = "docs/conventions.md"
/// skills = [
///     { source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f", skill_name = "release-notes" },
///     { source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f", skill_name = "changelog" },
/// ]
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct SkillResourcesConfig {
    /// The skills whose own Markdown resources (`references/*.md` inside
    /// the skill's directory) are served.
    pub skills: Vec<SkillKey>,
    /// The shared documents of a plugin, each read by the skills it names.
    pub shared_documents: Vec<SharedSkillDocumentConfig>,
}

impl SkillResourcesConfig {
    /// Declare `skills` for their own resources and `shared_documents`.
    /// Nothing is checked here: a configuration write and the skill source
    /// judge the declarations.
    pub fn new(
        skills: impl IntoIterator<Item = SkillKey>,
        shared_documents: impl IntoIterator<Item = SharedSkillDocumentConfig>,
    ) -> Self {
        Self {
            skills: skills.into_iter().collect(),
            shared_documents: shared_documents.into_iter().collect(),
        }
    }

    /// Whether the section declares nothing: no skill and no shared
    /// document.
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty() && self.shared_documents.is_empty()
    }
}

/// One Markdown document of a plugin that the skills it names may read,
/// each under its own key (`[[skills.resources.shared_documents]]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SharedSkillDocumentConfig {
    /// The plugin's root directory, an absolute path.
    pub plugin_root: String,
    /// The document's path inside the plugin root, its parts joined by
    /// `/`; the file name ends in `.md`.
    pub document: String,
    /// The skills that may read the document.
    pub skills: Vec<SkillKey>,
}

impl SharedSkillDocumentConfig {
    /// Declare the document at `document` inside `plugin_root` for
    /// `skills`. Nothing is checked here: a configuration write and the
    /// skill source judge the declaration.
    pub fn new(
        plugin_root: impl Into<String>,
        document: impl Into<String>,
        skills: impl IntoIterator<Item = SkillKey>,
    ) -> Self {
        Self {
            plugin_root: plugin_root.into(),
            document: document.into(),
            skills: skills.into_iter().collect(),
        }
    }
}

/// Why a configuration write refuses a declaration of `[skills.resources]`,
/// as a stable code. A refused write carries it beside the configuration
/// key of the declaration, so a caller never reads prose to know what was
/// refused. The list can grow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SkillResourceRefusalReason {
    /// A shared document names no skill, so it would grant nothing.
    NoSkill,
    /// A shared document's plugin root is not an absolute path.
    PluginRootNotAbsolute,
    /// A shared document's path is not a relative path of plain names to a
    /// Markdown file.
    DocumentPathRefused,
    /// A skill would get one listed name for two files: the same document
    /// path under another plugin root.
    ListingNameTaken,
    /// A skill would get more shared documents than one skill is served.
    TooManySharedDocuments,
}

impl SkillResourceRefusalReason {
    /// The code as it is written on the wire and printed.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoSkill => "no_skill",
            Self::PluginRootNotAbsolute => "plugin_root_not_absolute",
            Self::DocumentPathRefused => "document_path_refused",
            Self::ListingNameTaken => "listing_name_taken",
            Self::TooManySharedDocuments => "too_many_shared_documents",
        }
    }
}

impl std::fmt::Display for SkillResourceRefusalReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Source identity governance controls.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SkillsIdentityConfig {
    pub lineage: Vec<SourceIdentityLineage>,
    pub remaps: Vec<SkillKeyRemap>,
    pub aliases: Vec<SkillAlias>,
}

// ---------------------------------------------------------------------------
// Repository config
// ---------------------------------------------------------------------------

/// A named skill repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRepositoryConfig {
    /// Human-readable name (used in browsing, tracing, shadowing logs).
    pub name: String,
    /// Stable UUID for source governance.
    pub source_uuid: SourceUuid,
    /// Repository type and transport-specific config.
    #[serde(flatten)]
    pub transport: SkillRepoTransport,
}

/// Transport configuration for a skill repository.
///
/// `Debug` keeps the command, env names and URL location but redacts argument
/// values, env values and URL userinfo, query and fragment.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum SkillRepoTransport {
    Filesystem {
        path: String,
    },
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        env: std::collections::BTreeMap<String, String>,
        #[serde(default = "default_external_timeout_seconds")]
        timeout_seconds: u64,
    },
    Http {
        url: String,
        #[serde(default)]
        auth: Option<HttpSkillRepoAuth>,
        #[serde(default = "default_refresh_seconds")]
        refresh_seconds: u64,
        #[serde(default = "default_external_timeout_seconds")]
        timeout_seconds: u64,
    },
    Git {
        url: String,
        #[serde(default = "default_git_ref")]
        git_ref: String,
        #[serde(default)]
        ref_type: GitRefType,
        #[serde(default)]
        skills_root: Option<String>,
        #[serde(default)]
        auth: Option<GitSkillRepoAuth>,
        #[serde(default = "default_refresh_seconds")]
        refresh_seconds: u64,
        #[serde(default = "default_clone_depth")]
        depth: Option<usize>,
    },
}

impl std::fmt::Debug for SkillRepoTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use crate::redact::{RedactedList, RedactedUrl, RedactedValues};
        match self {
            Self::Filesystem { path } => f.debug_struct("Filesystem").field("path", path).finish(),
            Self::Stdio {
                command,
                args,
                cwd,
                env,
                timeout_seconds,
            } => f
                .debug_struct("Stdio")
                .field("command", command)
                .field("args", &RedactedList(args.len()))
                .field("cwd", cwd)
                .field("env", &RedactedValues::of(env.keys()))
                .field("timeout_seconds", timeout_seconds)
                .finish(),
            Self::Http {
                url,
                auth,
                refresh_seconds,
                timeout_seconds,
            } => f
                .debug_struct("Http")
                .field("url", &RedactedUrl(url))
                .field("auth", auth)
                .field("refresh_seconds", refresh_seconds)
                .field("timeout_seconds", timeout_seconds)
                .finish(),
            Self::Git {
                url,
                git_ref,
                ref_type,
                skills_root,
                auth,
                refresh_seconds,
                depth,
            } => f
                .debug_struct("Git")
                .field("url", &RedactedUrl(url))
                .field("git_ref", git_ref)
                .field("ref_type", ref_type)
                .field("skills_root", skills_root)
                .field("auth", auth)
                .field("refresh_seconds", refresh_seconds)
                .field("depth", depth)
                .finish(),
        }
    }
}

/// Typed HTTP skill-repository credential, parsed at config ingress.
///
/// Replaces the untagged `auth_header: Option<String>` + `auth_token:
/// Option<String>` string pair, whose half-set combinations were
/// unrepresentable as a real credential. The variant IS the auth scheme;
/// `meerkat-skills` folds it into its transport auth owner without
/// re-deriving meaning from optional strings. `Debug` redacts secret
/// material.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scheme", rename_all = "kebab-case")]
pub enum HttpSkillRepoAuth {
    /// `Authorization: Bearer <token>`.
    Bearer { token: String },
    /// Custom header credential (`<name>: <value>`).
    Header { name: String, value: String },
}

impl std::fmt::Debug for HttpSkillRepoAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bearer { .. } => f
                .debug_struct("Bearer")
                .field("token", &"<redacted>")
                .finish(),
            Self::Header { name, .. } => f
                .debug_struct("Header")
                .field("name", name)
                .field("value", &"<redacted>")
                .finish(),
        }
    }
}

/// Typed Git skill-repository credential, parsed at config ingress.
///
/// Replaces the untagged `auth_token: Option<String>` + `ssh_key:
/// Option<String>` string pair (both-set was ambiguous). `Debug` redacts the
/// token.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scheme", rename_all = "kebab-case")]
pub enum GitSkillRepoAuth {
    /// HTTPS token auth.
    Token { token: String },
    /// SSH private-key path.
    SshKey { path: String },
}

impl std::fmt::Debug for GitSkillRepoAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Token { .. } => f
                .debug_struct("Token")
                .field("token", &"<redacted>")
                .finish(),
            Self::SshKey { path } => f.debug_struct("SshKey").field("path", path).finish(),
        }
    }
}

fn default_refresh_seconds() -> u64 {
    300
}

fn default_external_timeout_seconds() -> u64 {
    15
}

fn default_git_ref() -> String {
    "main".to_string()
}

fn default_clone_depth() -> Option<usize> {
    Some(1)
}

/// Git ref type for version pinning.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GitRefType {
    #[default]
    Branch,
    Tag,
    Commit,
}

impl SkillsConfig {
    /// Canonical source identity records from built-ins + configured
    /// repositories. Callers should build a `SourceIdentityRegistry` from
    /// these before resolving source nodes.
    pub fn source_identity_records(&self) -> Vec<SourceIdentityRecord> {
        let mut records = default_source_identity_records();
        records.extend(self.repositories.iter().map(repository_to_identity_record));
        records
    }

    /// Build a source identity registry from repository config + governance overlays.
    pub fn build_source_identity_registry(&self) -> Result<SourceIdentityRegistry, SkillError> {
        SourceIdentityRegistry::build(
            self.source_identity_records(),
            self.identity.lineage.clone(),
            self.identity.remaps.clone(),
            self.identity.aliases.clone(),
        )
    }
}

/// Canonical source identity records for the built-in and project-local
/// sources that exist independently of user repository configuration.
pub fn default_source_identity_records() -> Vec<SourceIdentityRecord> {
    vec![
        SourceIdentityRecord {
            source_uuid: SourceUuid::builtin(),
            display_name: "embedded".to_string(),
            transport_kind: SourceTransportKind::Embedded,
            fingerprint: "embedded:inventory".to_string(),
            status: SourceIdentityStatus::Active,
        },
        SourceIdentityRecord {
            source_uuid: SourceUuid::project_local(),
            display_name: "project".to_string(),
            transport_kind: SourceTransportKind::Filesystem,
            fingerprint: "filesystem:.rkat/skills".to_string(),
            status: SourceIdentityStatus::Active,
        },
    ]
}

fn repository_to_identity_record(repo: &SkillRepositoryConfig) -> SourceIdentityRecord {
    SourceIdentityRecord {
        source_uuid: repo.source_uuid.clone(),
        display_name: repo.name.clone(),
        transport_kind: repository_transport_kind(&repo.transport),
        fingerprint: repository_fingerprint(repo),
        status: SourceIdentityStatus::Active,
    }
}

fn repository_transport_kind(transport: &SkillRepoTransport) -> SourceTransportKind {
    match transport {
        SkillRepoTransport::Filesystem { .. } => SourceTransportKind::Filesystem,
        SkillRepoTransport::Stdio { .. } => SourceTransportKind::Stdio,
        SkillRepoTransport::Http { .. } => SourceTransportKind::Http,
        SkillRepoTransport::Git { .. } => SourceTransportKind::Git,
    }
}

fn repository_fingerprint(repo: &SkillRepositoryConfig) -> String {
    // Deterministic fingerprint derived from the configured source location/transport.
    // Keep this stable to ensure deterministic governance behavior across restarts.
    let material = match &repo.transport {
        SkillRepoTransport::Filesystem { path } => format!("filesystem:{path}"),
        SkillRepoTransport::Stdio {
            command, cwd, env, ..
        } => format!("stdio:{command}:{cwd:?}:{env:?}"),
        SkillRepoTransport::Http { url, .. } => format!("http:{url}"),
        SkillRepoTransport::Git {
            url,
            git_ref,
            ref_type,
            skills_root,
            ..
        } => format!("git:{url}:{git_ref}:{ref_type:?}:{skills_root:?}"),
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write(material.as_bytes());
    let hash = hasher.finish();
    let mut fp = String::with_capacity(19);
    fp.push_str("repo-");
    let _ = write!(&mut fp, "{hash:016x}");
    fp
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn test_source_uuid() -> &'static str {
        "dc256086-0d2f-4f61-a307-320d4148107f"
    }

    #[test]
    fn test_default_config() {
        let config = SkillsConfig::default();
        assert!(config.enabled);
        assert_eq!(config.max_injection_bytes, 32 * 1024);
        assert_eq!(config.inventory_threshold, 12);
        assert!(config.repositories.is_empty());
    }

    #[test]
    fn test_parse_filesystem_repo() {
        let toml = r#"
enabled = true

[[repositories]]
name = "project"
source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f"
type = "filesystem"
path = ".rkat/skills"
"#;
        let config: SkillsConfig = toml::from_str(toml).unwrap();
        assert_eq!(config.repositories.len(), 1);
        assert_eq!(config.repositories[0].name, "project");
        assert_eq!(
            config.repositories[0].source_uuid.to_string(),
            test_source_uuid()
        );
        assert!(matches!(
            &config.repositories[0].transport,
            SkillRepoTransport::Filesystem { path } if path == ".rkat/skills"
        ));
    }

    #[test]
    fn test_parse_http_repo() {
        let toml = r#"
[[repositories]]
name = "external-http"
source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f"
type = "http"
url = "http://localhost:8080/api"
refresh_seconds = 60
auth = { scheme = "header", name = "X-API-Key", value = "secret" }
"#;
        let config: SkillsConfig = toml::from_str(toml).unwrap();
        assert_eq!(config.repositories.len(), 1);
        let SkillRepoTransport::Http {
            url,
            auth,
            refresh_seconds,
            ..
        } = &config.repositories[0].transport
        else {
            unreachable!("Expected Http transport");
        };
        assert_eq!(url, "http://localhost:8080/api");
        assert_eq!(
            auth,
            &Some(HttpSkillRepoAuth::Header {
                name: "X-API-Key".into(),
                value: "secret".into(),
            })
        );
        assert_eq!(*refresh_seconds, 60);
    }

    #[test]
    fn test_parse_http_repo_bearer_auth() {
        let toml = r#"
[[repositories]]
name = "external-http"
source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f"
type = "http"
url = "https://skills.example/api"
auth = { scheme = "bearer", token = "secret" }
"#;
        let config: SkillsConfig = toml::from_str(toml).unwrap();
        let SkillRepoTransport::Http { auth, .. } = &config.repositories[0].transport else {
            unreachable!("Expected Http transport");
        };
        assert_eq!(
            auth,
            &Some(HttpSkillRepoAuth::Bearer {
                token: "secret".into()
            })
        );
    }

    #[test]
    fn skill_repo_transport_debug_redacts_env_args_and_url_credentials() {
        const SECRET: &str = "sk-live-secret-value";
        let transports = [
            SkillRepoTransport::Stdio {
                command: "skills-server".into(),
                args: vec!["--token".into(), SECRET.into()],
                cwd: None,
                env: std::collections::BTreeMap::from([(
                    "SKILLS_TOKEN".to_string(),
                    SECRET.to_string(),
                )]),
                timeout_seconds: 15,
            },
            SkillRepoTransport::Http {
                url: format!("https://skills.example.com/index?key={SECRET}"),
                auth: None,
                refresh_seconds: 300,
                timeout_seconds: 15,
            },
            SkillRepoTransport::Git {
                url: format!("https://x-access-token:{SECRET}@github.com/org/skills.git"),
                git_ref: "main".into(),
                ref_type: GitRefType::default(),
                skills_root: None,
                auth: None,
                refresh_seconds: 300,
                depth: Some(1),
            },
        ];
        let rendered = format!("{transports:?} {transports:#?}");
        assert!(!rendered.contains(SECRET), "secret leaked: {rendered}");
        for kept in [
            "skills-server",
            "SKILLS_TOKEN",
            "https://skills.example.com/index?<redacted>",
            "https://<redacted>@github.com/org/skills.git",
        ] {
            assert!(rendered.contains(kept), "missing {kept}: {rendered}");
        }
    }

    #[test]
    fn test_repo_credentials_are_redacted_in_debug() {
        let http = HttpSkillRepoAuth::Bearer {
            token: "super-secret".into(),
        };
        let header = HttpSkillRepoAuth::Header {
            name: "X-API-Key".into(),
            value: "super-secret".into(),
        };
        let git = GitSkillRepoAuth::Token {
            token: "ghp_super_secret".into(),
        };
        for debug in [
            format!("{http:?}"),
            format!("{header:?}"),
            format!("{git:?}"),
        ] {
            assert!(
                !debug.contains("secret"),
                "credential material must not leak through Debug: {debug}"
            );
        }
    }

    #[test]
    fn test_partial_typed_credential_is_rejected_at_ingress() {
        // A typed credential must be complete: a bearer scheme without its
        // token (or a header scheme without name/value) fails closed at parse
        // time — no half-set credential state is representable.
        let toml = r#"
[[repositories]]
name = "external-http"
source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f"
type = "http"
url = "https://skills.example/api"
auth = { scheme = "bearer" }
"#;
        assert!(
            toml::from_str::<SkillsConfig>(toml).is_err(),
            "incomplete typed credentials must be rejected"
        );
    }

    #[test]
    fn test_parse_stdio_repo() {
        let toml = r#"
[[repositories]]
name = "external-stdio"
source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f"
type = "stdio"
command = "node"
args = ["skills-server.js", "--mode", "stdio"]
cwd = ".rkat/skills"
timeout_seconds = 7
"#;
        let config: SkillsConfig = toml::from_str(toml).unwrap();
        let SkillRepoTransport::Stdio {
            command,
            args,
            cwd,
            timeout_seconds,
            ..
        } = &config.repositories[0].transport
        else {
            unreachable!("Expected Stdio transport");
        };
        assert_eq!(command, "node");
        assert_eq!(args.len(), 3);
        assert_eq!(cwd.as_deref(), Some(".rkat/skills"));
        assert_eq!(*timeout_seconds, 7);
    }

    #[test]
    fn test_parse_git_repo() {
        let toml = r#"
[[repositories]]
name = "company"
source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f"
type = "git"
url = "https://github.com/company/skills.git"
git_ref = "v1.2.0"
ref_type = "tag"
auth = { scheme = "token", token = "ghp_token" }
"#;
        let config: SkillsConfig = toml::from_str(toml).unwrap();
        assert_eq!(config.repositories.len(), 1);
        let SkillRepoTransport::Git {
            url,
            git_ref,
            ref_type,
            auth,
            ..
        } = &config.repositories[0].transport
        else {
            unreachable!("Expected Git transport");
        };
        assert_eq!(url, "https://github.com/company/skills.git");
        assert_eq!(git_ref, "v1.2.0");
        assert!(matches!(ref_type, GitRefType::Tag));
        assert_eq!(
            auth,
            &Some(GitSkillRepoAuth::Token {
                token: "ghp_token".into()
            })
        );
    }

    #[test]
    fn test_missing_source_uuid_is_rejected() {
        let toml = r#"
[[repositories]]
name = "project"
type = "filesystem"
path = ".rkat/skills"
"#;
        let result = toml::from_str::<SkillsConfig>(toml);
        assert!(result.is_err(), "source_uuid must be required");
    }

    fn resource_key(skill: &str) -> SkillKey {
        SkillKey::new(
            SourceUuid::parse(test_source_uuid()).unwrap(),
            crate::skills::SkillName::parse(skill).unwrap(),
        )
    }

    #[test]
    fn resources_declare_nothing_by_default_and_are_not_written() {
        let config = SkillsConfig::default();
        assert!(config.resources.is_empty());
        let json = serde_json::to_value(&config).unwrap();
        assert!(json.get("resources").is_none(), "{json}");
        let toml = toml::to_string(&config).unwrap();
        assert!(!toml.contains("resources"), "{toml}");
        // A document that does not state the section declares nothing.
        let parsed: SkillsConfig = toml::from_str("enabled = true\n").unwrap();
        assert!(parsed.resources.is_empty());
        let parsed: SkillsConfig = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(parsed.resources.is_empty());
    }

    #[test]
    fn resources_read_from_toml_and_json_and_are_written_back() {
        let expected = SkillResourcesConfig::new(
            [resource_key("alpha")],
            [SharedSkillDocumentConfig::new(
                "/opt/plugins/team",
                "docs/conventions.md",
                [resource_key("alpha"), resource_key("beta")],
            )],
        );
        assert!(!expected.is_empty());

        let toml = r#"
[resources]
skills = [{ source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f", skill_name = "alpha" }]

[[resources.shared_documents]]
plugin_root = "/opt/plugins/team"
document = "docs/conventions.md"
skills = [
    { source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f", skill_name = "alpha" },
    { source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f", skill_name = "beta" },
]
"#;
        let from_toml: SkillsConfig = toml::from_str(toml).unwrap();
        assert_eq!(from_toml.resources, expected);

        let json = serde_json::json!({
            "resources": {
                "skills": [{ "source_uuid": test_source_uuid(), "skill_name": "alpha" }],
                "shared_documents": [{
                    "plugin_root": "/opt/plugins/team",
                    "document": "docs/conventions.md",
                    "skills": [
                        { "source_uuid": test_source_uuid(), "skill_name": "alpha" },
                        { "source_uuid": test_source_uuid(), "skill_name": "beta" },
                    ],
                }],
            },
        });
        let from_json: SkillsConfig = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(from_json.resources, expected);

        // A stated section is written whole and reads back equal.
        assert_eq!(
            serde_json::to_value(&from_toml).unwrap()["resources"],
            json["resources"]
        );
        let written = toml::to_string(&from_toml).unwrap();
        let read_back: SkillsConfig = toml::from_str(&written).unwrap();
        assert_eq!(read_back.resources, expected, "{written}");
    }

    #[test]
    fn resources_with_one_list_stated_keep_the_other_empty() {
        let own_only: SkillsConfig = toml::from_str(
            r#"
[resources]
skills = [{ source_uuid = "dc256086-0d2f-4f61-a307-320d4148107f", skill_name = "alpha" }]
"#,
        )
        .unwrap();
        assert_eq!(
            own_only.resources,
            SkillResourcesConfig::new([resource_key("alpha")], [])
        );
        // Both lists are written once the section states anything.
        assert_eq!(
            serde_json::to_value(&own_only).unwrap()["resources"]["shared_documents"],
            serde_json::json!([])
        );
    }

    #[test]
    fn resources_refuse_members_they_do_not_hold_and_keys_that_do_not_read() {
        for (case, toml) in [
            (
                "a member the section does not hold",
                "[resources]\nskill = []\n",
            ),
            (
                "a member a shared document does not hold",
                "[[resources.shared_documents]]\nplugin_root = \"/p\"\ndocument = \"a.md\"\n\
                 skills = []\npath = \"a.md\"\n",
            ),
            (
                "a shared document without a skill list",
                "[[resources.shared_documents]]\nplugin_root = \"/p\"\ndocument = \"a.md\"\n",
            ),
            (
                "a shared document without a plugin root",
                "[[resources.shared_documents]]\ndocument = \"a.md\"\nskills = []\n",
            ),
            (
                "a key without a source id",
                "[resources]\nskills = [{ skill_name = \"alpha\" }]\n",
            ),
            (
                "a source id that is no UUID",
                "[resources]\nskills = [{ source_uuid = \"project\", skill_name = \"alpha\" }]\n",
            ),
            (
                "a skill name that is no slug",
                "[resources]\nskills = [{ source_uuid = \
                 \"dc256086-0d2f-4f61-a307-320d4148107f\", skill_name = \"Alpha Beta\" }]\n",
            ),
            (
                "a key written as one string",
                "[resources]\nskills = [\"dc256086-0d2f-4f61-a307-320d4148107f/alpha\"]\n",
            ),
        ] {
            assert!(
                toml::from_str::<SkillsConfig>(toml).is_err(),
                "{case} must be refused when the document is read"
            );
        }
    }

    #[test]
    fn test_build_identity_registry_from_config_rejects_partial_split_remap() {
        let cfg = SkillsConfig {
            repositories: vec![
                SkillRepositoryConfig {
                    name: "old".to_string(),
                    source_uuid: SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f")
                        .expect("uuid"),
                    transport: SkillRepoTransport::Filesystem {
                        path: ".rkat/skills-old".to_string(),
                    },
                },
                SkillRepositoryConfig {
                    name: "new-a".to_string(),
                    source_uuid: SourceUuid::parse("a93d587d-8f44-438f-8189-6e8cf549f6e7")
                        .expect("uuid"),
                    transport: SkillRepoTransport::Filesystem {
                        path: ".rkat/skills-a".to_string(),
                    },
                },
                SkillRepositoryConfig {
                    name: "new-b".to_string(),
                    source_uuid: SourceUuid::parse("e8df561d-d38f-4242-af55-3a6efb34c950")
                        .expect("uuid"),
                    transport: SkillRepoTransport::Filesystem {
                        path: ".rkat/skills-b".to_string(),
                    },
                },
            ],
            identity: SkillsIdentityConfig {
                lineage: vec![SourceIdentityLineage {
                    event_id: "split-1".to_string(),
                    recorded_at_unix_secs: 1,
                    required_from_skills: vec![
                        crate::skills::SkillName::parse("email-extractor").expect("skill"),
                        crate::skills::SkillName::parse("pdf-processing").expect("skill"),
                    ],
                    event: crate::skills::SourceIdentityLineageEvent::Split {
                        from: SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f")
                            .expect("uuid"),
                        into: vec![
                            SourceUuid::parse("a93d587d-8f44-438f-8189-6e8cf549f6e7")
                                .expect("uuid"),
                            SourceUuid::parse("e8df561d-d38f-4242-af55-3a6efb34c950")
                                .expect("uuid"),
                        ],
                    },
                }],
                remaps: vec![SkillKeyRemap {
                    from: crate::skills::SkillKey {
                        source_uuid: SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f")
                            .expect("uuid"),
                        skill_name: crate::skills::SkillName::parse("email-extractor")
                            .expect("skill"),
                    },
                    to: crate::skills::SkillKey {
                        source_uuid: SourceUuid::parse("a93d587d-8f44-438f-8189-6e8cf549f6e7")
                            .expect("uuid"),
                        skill_name: crate::skills::SkillName::parse("mail-extractor")
                            .expect("skill"),
                    },
                    reason: None,
                }],
                aliases: vec![],
            },
            ..SkillsConfig::default()
        };

        let result = cfg.build_source_identity_registry();
        assert!(matches!(result, Err(SkillError::MissingSkillRemaps { .. })));
    }
}
