//! Filesystem skill source.
//!
//! Post-V4: the filesystem source constructs `SkillKey` directly from the
//! configured `source_uuid` plus the on-disk directory slug. There is no
//! legacy "slash path" string parsing — the old `parse_legacy_as_key` path
//! is deleted. A filesystem skill is addressed solely by its
//! `(source_uuid, skill_name)` tuple.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use meerkat_core::skills::{
    SkillArtifact, SkillArtifactContent, SkillDescriptor, SkillDocument, SkillError, SkillFilter,
    SkillKey, SkillName, SkillScope, SkillSource, SourceHealthSnapshot, SourceHealthThresholds,
    SourceUuid, apply_filter, classify_source_health,
};

use crate::parser::parse_skill_md;

/// The directory, inside a skill's own directory, whose Markdown files are
/// that skill's resources.
const RESOURCE_DIRECTORY: &str = "references";

/// The extension of a resource file.
const RESOURCE_EXTENSION: &str = ".md";

/// Media type of the resources a filesystem skill serves.
const RESOURCE_MIME_TYPE: &str = "text/markdown";

/// The most resources one filesystem skill serves; a skill with more answers
/// an error for the listing and for every read.
pub const MAX_SKILL_RESOURCES: usize = 64;

/// The largest resource, in bytes, a read of a filesystem skill returns; a
/// larger one is listed with its length and its read answers an error.
pub const MAX_SKILL_RESOURCE_BYTES: u64 = 256 * 1024;

/// One resource of a skill: the path it is listed and read under, and the
/// file that path resolved to when the skill's directory was read.
struct SkillResource {
    path: String,
    file: PathBuf,
    byte_length: u64,
}

/// Filesystem-backed skill source rooted at `root`.
pub struct FilesystemSkillSource {
    root: PathBuf,
    scope: SkillScope,
    source_uuid: SourceUuid,
    thresholds: SourceHealthThresholds,
    health: Arc<RwLock<SourceHealthSnapshot>>,
    // A shared predicate, which a panic cannot leave half-changed, so the
    // source stays `UnwindSafe` and `RefUnwindSafe`.
    untrusted_targets: Option<std::panic::AssertUnwindSafe<crate::UntrustedPaths>>,
    // The skills whose own Markdown resources the host lets this source
    // serve. Empty unless the host names one.
    resource_skills: BTreeSet<SkillName>,
}

impl FilesystemSkillSource {
    pub fn new(root: impl Into<PathBuf>, scope: SkillScope) -> Self {
        Self::new_with_identity(
            root,
            scope,
            SourceUuid::builtin(),
            SourceHealthThresholds::default(),
        )
    }

    pub fn new_with_identity(
        root: impl Into<PathBuf>,
        scope: SkillScope,
        source_uuid: SourceUuid,
        thresholds: SourceHealthThresholds,
    ) -> Self {
        Self {
            root: root.into(),
            scope,
            source_uuid,
            thresholds,
            health: Arc::new(RwLock::new(SourceHealthSnapshot::default())),
            untrusted_targets: None,
            resource_skills: BTreeSet::new(),
        }
    }

    /// Let the skill resource tools serve the own Markdown of the skills
    /// `skills` names. A host opts in per source and per skill; a source
    /// built without this call serves no resources, as before.
    ///
    /// For a named skill this source loads, the resource listing is the
    /// regular files `references/*.md` directly inside the skill's own
    /// directory (no name starting with a dot), each as
    /// `references/<name>.md`, and a read returns the content of a path
    /// equal to a listed one. A named skill with no such file answers an
    /// empty listing.
    ///
    /// Nothing else is served. A skill the host did not name, a key of
    /// another source and a skill this source does not load answer
    /// [`SkillError::NotFound`], as a source without resources does. An
    /// entry that resolves, through a link, outside the skill's own directory
    /// is not listed. A read of any path that is not a listed one (a file of
    /// another skill, a shared document, a path with `..`, an absolute path)
    /// answers [`SkillError::Load`], and so do a skill with more than
    /// [`MAX_SKILL_RESOURCES`] resources, a resource longer than
    /// [`MAX_SKILL_RESOURCE_BYTES`] and one that is not UTF-8.
    #[must_use]
    pub fn with_skill_resources(mut self, skills: impl IntoIterator<Item = SkillName>) -> Self {
        self.resource_skills.extend(skills);
        self
    }

    /// Judge each skill a link leads out of this source's directory where
    /// the link leads: one at a path `untrusted` names is not read. A host
    /// that confines its launches passes the paths its confined processes
    /// could change, so such a process cannot supply a skill through a link
    /// in a directory the host trusts.
    #[must_use]
    pub fn with_untrusted_targets(mut self, untrusted: crate::UntrustedPaths) -> Self {
        self.untrusted_targets = Some(std::panic::AssertUnwindSafe(untrusted));
        self
    }

    /// Whether the skill in `skill_dir` (the directory or its `SKILL.md`)
    /// leads through a link out of this source's directory to a path the
    /// host does not trust.
    fn links_to_untrusted(&self, skill_dir: &Path) -> bool {
        self.untrusted_targets.as_ref().is_some_and(|untrusted| {
            let untrusted = &untrusted.0;
            super::leads_out_to_untrusted(&self.root, skill_dir, true, untrusted)
                || super::leads_out_to_untrusted(
                    &self.root,
                    &skill_dir.join("SKILL.md"),
                    false,
                    untrusted,
                )
        })
    }

    fn discover_skill_directories(base: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(base) else {
            return out;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.join("SKILL.md").is_file() {
                    out.push(path);
                } else {
                    out.extend(Self::discover_skill_directories(&path));
                }
            }
        }
        out
    }

    fn skill_key_for_dir(&self, skill_dir: &Path) -> Option<SkillKey> {
        let file_name = skill_dir.file_name()?.to_str()?;
        let skill_name = SkillName::parse(file_name).ok()?;
        Some(SkillKey {
            source_uuid: self.source_uuid.clone(),
            skill_name,
        })
    }

    /// Record the latest scan's invalid/total counts into the typed
    /// source-health snapshot, classified via the shared thresholds. A lock
    /// poison is non-fatal for diagnostics, so it is left to surface on the
    /// next successful write.
    fn record_health(&self, invalid_count: u32, total_count: u32) {
        let invalid_ratio = if total_count == 0 {
            0.0
        } else {
            invalid_count as f32 / total_count as f32
        };
        let snapshot = SourceHealthSnapshot {
            state: classify_source_health(invalid_ratio, 0, false, self.thresholds),
            invalid_ratio,
            invalid_count,
            total_count,
            failure_streak: 0,
            handshake_failed: false,
        };
        if let Ok(mut health) = self.health.write() {
            *health = snapshot;
        }
    }

    /// The resources of `key`, sorted by path, when the host named the skill
    /// and this source loads it. [`SkillError::NotFound`] otherwise: a skill
    /// the host did not name has no resource listing here, exactly as in a
    /// source that serves no resources.
    async fn skill_resources(&self, key: &SkillKey) -> Result<Vec<SkillResource>, SkillError> {
        if key.source_uuid != self.source_uuid || !self.resource_skills.contains(&key.skill_name) {
            return Err(SkillError::NotFound { key: key.clone() });
        }
        // The skill must be one this source loads: its directory directly
        // under the root, `SKILL.md` present and parsing, not linked to a
        // path the host does not trust.
        self.load(key).await?;
        let skill_dir = self
            .root
            .join(key.skill_name.as_str())
            .canonicalize()
            .map_err(|err| {
                SkillError::Load(format!("resolve the directory of skill {key}: {err}").into())
            })?;
        Self::enumerate_resources(key, &skill_dir)
    }

    /// The Markdown files directly inside `skill_dir/references`, where
    /// `skill_dir` is the resolved directory of the skill. An entry counts
    /// only when its name ends in `.md` and does not start with a dot, and
    /// when it resolves to a regular file inside `skill_dir`: an entry a
    /// link leads out of the skill's own directory is not a resource of this
    /// skill, wherever the link leads.
    fn enumerate_resources(
        key: &SkillKey,
        skill_dir: &Path,
    ) -> Result<Vec<SkillResource>, SkillError> {
        let directory = skill_dir.join(RESOURCE_DIRECTORY);
        if !directory.is_dir() {
            return Ok(Vec::new());
        }
        let unreadable = |err: std::io::Error| {
            SkillError::Load(format!("read the resources of skill {key}: {err}").into())
        };
        let mut resources = Vec::new();
        for entry in std::fs::read_dir(&directory).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if name.starts_with('.') || !name.ends_with(RESOURCE_EXTENSION) {
                continue;
            }
            let Ok(file) = entry.path().canonicalize() else {
                continue;
            };
            if !file.starts_with(skill_dir) {
                tracing::warn!(
                    skill = %key,
                    resource = name,
                    "skipping skill resource: it links out of the skill's own directory"
                );
                continue;
            }
            let Ok(metadata) = std::fs::metadata(&file) else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            resources.push(SkillResource {
                path: format!("{RESOURCE_DIRECTORY}/{name}"),
                file,
                byte_length: metadata.len(),
            });
        }
        if resources.len() > MAX_SKILL_RESOURCES {
            return Err(SkillError::Load(
                format!(
                    "skill {key} has {} resources, more than the limit of {MAX_SKILL_RESOURCES}",
                    resources.len()
                )
                .into(),
            ));
        }
        resources.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(resources)
    }
}

/// Read one resource whole, from the file its path resolved to when the
/// skill's directory was read. Refuses a resource longer than
/// [`MAX_SKILL_RESOURCE_BYTES`], also one that grew after it was listed, and
/// one that is not UTF-8.
fn read_resource(key: &SkillKey, resource: &SkillResource) -> Result<String, SkillError> {
    let path = &resource.path;
    let too_long = || {
        SkillError::Load(
            format!(
                "resource '{path}' of skill {key} is longer than the limit of \
                 {MAX_SKILL_RESOURCE_BYTES} bytes"
            )
            .into(),
        )
    };
    let unreadable = |err: std::io::Error| {
        SkillError::Load(format!("read resource '{path}' of skill {key}: {err}").into())
    };
    if resource.byte_length > MAX_SKILL_RESOURCE_BYTES {
        return Err(too_long());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&resource.file)
        .map_err(unreadable)?
        .take(MAX_SKILL_RESOURCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if !u64::try_from(bytes.len()).is_ok_and(|length| length <= MAX_SKILL_RESOURCE_BYTES) {
        return Err(too_long());
    }
    String::from_utf8(bytes).map_err(|_| {
        SkillError::Load(format!("resource '{path}' of skill {key} is not valid UTF-8").into())
    })
}

impl SkillSource for FilesystemSkillSource {
    async fn list(&self, filter: &SkillFilter) -> Result<Vec<SkillDescriptor>, SkillError> {
        let mut all: Vec<SkillDescriptor> = Vec::new();
        let mut invalid_count: u32 = 0;
        let mut total_count: u32 = 0;
        for dir in Self::discover_skill_directories(&self.root) {
            if self.links_to_untrusted(&dir) {
                tracing::warn!(
                    ?dir,
                    "skipping filesystem skill: it links to a path a confined process can change"
                );
                continue;
            }
            total_count = total_count.saturating_add(1);
            let Some(key) = self.skill_key_for_dir(&dir) else {
                // Directory name is not a valid skill slug — record it as
                // invalid source-health rather than silently dropping it.
                invalid_count = invalid_count.saturating_add(1);
                tracing::warn!(?dir, "skipping filesystem skill: invalid directory slug");
                continue;
            };
            let content = match std::fs::read_to_string(dir.join("SKILL.md")) {
                Ok(s) => s,
                Err(err) => {
                    invalid_count = invalid_count.saturating_add(1);
                    tracing::warn!(?dir, "skipping unreadable filesystem skill: {err}");
                    continue;
                }
            };
            let expected = key.skill_name.as_str().to_string();
            match parse_skill_md(key.clone(), self.scope, &content, Some(&expected)) {
                Ok(doc) => all.push(doc.descriptor),
                Err(err) => {
                    invalid_count = invalid_count.saturating_add(1);
                    tracing::warn!(?dir, "skipping filesystem skill: {err}");
                }
            }
        }

        self.record_health(invalid_count, total_count);
        Ok(apply_filter(&all, filter))
    }

    async fn load(&self, key: &SkillKey) -> Result<SkillDocument, SkillError> {
        if key.source_uuid != self.source_uuid {
            return Err(SkillError::NotFound { key: key.clone() });
        }
        let dir = self.root.join(key.skill_name.as_str());
        if !dir.join("SKILL.md").is_file() || self.links_to_untrusted(&dir) {
            return Err(SkillError::NotFound { key: key.clone() });
        }
        let content = std::fs::read_to_string(dir.join("SKILL.md"))
            .map_err(|e| SkillError::Load(format!("read {}: {e}", dir.display()).into()))?;
        parse_skill_md(
            key.clone(),
            self.scope,
            &content,
            Some(key.skill_name.as_str()),
        )
    }

    async fn health_snapshot(&self) -> Result<SourceHealthSnapshot, SkillError> {
        Ok(self.health.read().map(|s| s.clone()).unwrap_or_default())
    }

    /// The resources of a skill the host named with
    /// [`FilesystemSkillSource::with_skill_resources`]; for every other key
    /// the answer of a source that serves no resources.
    async fn list_artifacts(&self, key: &SkillKey) -> Result<Vec<SkillArtifact>, SkillError> {
        Ok(self
            .skill_resources(key)
            .await?
            .into_iter()
            .map(|resource| SkillArtifact {
                path: resource.path,
                mime_type: RESOURCE_MIME_TYPE.to_string(),
                byte_length: usize::try_from(resource.byte_length).unwrap_or(usize::MAX),
            })
            .collect())
    }

    /// The content of one listed resource. The path must equal a listed one:
    /// no path is joined to a directory, so nothing outside the listing can
    /// be named.
    async fn read_artifact(
        &self,
        key: &SkillKey,
        artifact_path: &str,
    ) -> Result<SkillArtifactContent, SkillError> {
        let resources = self.skill_resources(key).await?;
        let Some(resource) = resources
            .into_iter()
            .find(|resource| resource.path == artifact_path)
        else {
            return Err(SkillError::Load(
                format!("skill {key} has no resource '{artifact_path}'").into(),
            ));
        };
        let content = read_resource(key, &resource)?;
        Ok(SkillArtifactContent {
            path: resource.path,
            mime_type: RESOURCE_MIME_TYPE.to_string(),
            content,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use meerkat_core::skills::SourceHealthState;

    fn write_skill(root: &std::path::Path, dir: &str, contents: &str) {
        let skill_dir = root.join(dir);
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(skill_dir.join("SKILL.md"), contents).unwrap();
    }

    #[tokio::test]
    async fn list_records_invalid_skill_in_source_health() {
        // Row #220: a directory with an invalid SKILL.md must surface in typed
        // source-health (invalid_count==1, non-Healthy) rather than being
        // silently filtered out of the inventory with a Default snapshot.
        let tmp = tempfile::tempdir().unwrap();
        let source_uuid = SourceUuid::builtin();

        // One valid skill, one with broken frontmatter (missing delimiter).
        write_skill(
            tmp.path(),
            "alpha",
            "---\nname: alpha\ndescription: valid alpha\n---\nbody\n",
        );
        write_skill(tmp.path(), "broken", "no frontmatter here at all");

        let source = FilesystemSkillSource::new_with_identity(
            tmp.path().to_path_buf(),
            SkillScope::Project,
            source_uuid,
            SourceHealthThresholds::default(),
        );

        let listed = source.list(&SkillFilter::default()).await.unwrap();
        assert_eq!(listed.len(), 1, "only the valid skill is listed");
        assert_eq!(listed[0].key.skill_name.as_str(), "alpha");

        let health = source.health_snapshot().await.unwrap();
        assert_eq!(health.invalid_count, 1, "the broken SKILL.md must count");
        assert_eq!(health.total_count, 2);
        assert_ne!(
            health.state,
            SourceHealthState::Healthy,
            "an invalid skill must degrade source health, not stay Default-Healthy"
        );
    }
}
