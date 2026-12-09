//! `[skills.resources]` as the declarations of a filesystem skill source.
//!
//! The configuration names skills by their keys; a filesystem skill source
//! takes the names of its own skills. This module is the one place where
//! the configuration becomes a source's declarations, and it makes them
//! with the source's own constructors
//! ([`FilesystemSkillSource::with_skill_resources`],
//! [`SharedSkillDocument::new`] and
//! [`FilesystemSkillSource::with_shared_document`]): what a declaration may
//! say is judged there and nowhere else. A configuration write asks
//! [`validate_skill_resources`], which reads no file system.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use meerkat_core::skills::{SkillError, SkillName, SkillScope, SourceHealthThresholds, SourceUuid};
use meerkat_core::skills_config::{SharedSkillDocumentConfig, SkillResourcesConfig};

use crate::source::{FilesystemSkillSource, SharedSkillDocument};

/// Why a declaration of `[skills.resources]` is refused.
#[derive(Debug)]
#[non_exhaustive]
pub enum SkillResourceRefusal {
    /// A shared document names no skill, so it would grant nothing.
    NoSkill,
    /// The filesystem skill source refuses the declaration: a plugin root
    /// that is not absolute, a document path that is no relative path of
    /// plain names to a Markdown file, one listed name that would stand
    /// for two files of a skill, or more shared documents than one skill
    /// is served.
    Source(SkillError),
}

impl fmt::Display for SkillResourceRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSkill => f.write_str("it names no skill that may read the document"),
            // The source's own words, without the prefix of a load failure.
            Self::Source(SkillError::Load(cause)) => f.write_str(cause),
            Self::Source(error) => write!(f, "{error}"),
        }
    }
}

/// A declaration of `[skills.resources]` that is refused: the configuration
/// key it sits under, and why.
#[derive(Debug)]
pub struct RefusedSkillResourceDeclaration {
    key: String,
    refusal: SkillResourceRefusal,
}

impl RefusedSkillResourceDeclaration {
    fn shared_document(index: usize, refusal: SkillResourceRefusal) -> Self {
        Self {
            key: format!("skills.resources.shared_documents[{index}]"),
            refusal,
        }
    }

    /// The configuration key of the refused declaration, for example
    /// `skills.resources.shared_documents[1]` (the second shared document,
    /// counted from zero).
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Why the declaration is refused.
    pub fn refusal(&self) -> &SkillResourceRefusal {
        &self.refusal
    }
}

impl fmt::Display for RefusedSkillResourceDeclaration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.key, self.refusal)
    }
}

impl std::error::Error for RefusedSkillResourceDeclaration {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.refusal {
            SkillResourceRefusal::NoSkill => None,
            SkillResourceRefusal::Source(error) => Some(error),
        }
    }
}

/// The shared documents of a configuration as the source's own
/// declarations. A document whose skills sit in several sources becomes one
/// declaration for each of them.
struct SharedDeclarations {
    /// By position in the configuration: the declaration for each source
    /// the document's skills name.
    accepted: Vec<(usize, BTreeMap<SourceUuid, SharedSkillDocument>)>,
    /// By position in the configuration: the documents no source is asked
    /// about.
    refused: Vec<(usize, SkillResourceRefusal)>,
}

impl SharedDeclarations {
    fn of(documents: &[SharedSkillDocumentConfig]) -> Self {
        let mut declarations = Self {
            accepted: Vec::new(),
            refused: Vec::new(),
        };
        for (index, document) in documents.iter().enumerate() {
            match Self::by_source(document) {
                Ok(by_source) => declarations.accepted.push((index, by_source)),
                Err(refusal) => declarations.refused.push((index, refusal)),
            }
        }
        declarations
    }

    fn by_source(
        document: &SharedSkillDocumentConfig,
    ) -> Result<BTreeMap<SourceUuid, SharedSkillDocument>, SkillResourceRefusal> {
        if document.skills.is_empty() {
            return Err(SkillResourceRefusal::NoSkill);
        }
        let mut names: BTreeMap<&SourceUuid, Vec<SkillName>> = BTreeMap::new();
        for key in &document.skills {
            names
                .entry(&key.source_uuid)
                .or_default()
                .push(key.skill_name.clone());
        }
        names
            .into_iter()
            .map(|(source_uuid, names)| {
                SharedSkillDocument::new(&document.plugin_root, &document.document, names)
                    .map(|declaration| (source_uuid.clone(), declaration))
                    .map_err(|error| SkillResourceRefusal::Source(error.into()))
            })
            .collect()
    }
}

/// The filesystem source `build` makes, with what `resources` declares for
/// the skills of `source_uuid`: the skills named for their own resources,
/// then each shared document in the order of the configuration. A shared
/// document the source refuses is added to `refused` and costs nothing
/// else: the source keeps every declaration made before it and takes the
/// ones after it.
fn declared_source(
    resources: &SkillResourcesConfig,
    shared: &SharedDeclarations,
    source_uuid: &SourceUuid,
    build: &dyn Fn() -> FilesystemSkillSource,
    refused: &mut Vec<(usize, SkillResourceRefusal)>,
) -> FilesystemSkillSource {
    let own = || {
        build().with_skill_resources(
            resources
                .skills
                .iter()
                .filter(|key| key.source_uuid == *source_uuid)
                .map(|key| key.skill_name.clone()),
        )
    };
    // The source with its own resources and the shared documents `made`,
    // each of which a source took before.
    let remake = |made: &[&SharedSkillDocument]| {
        made.iter().try_fold(own(), |source, declaration| {
            source.with_shared_document((*declaration).clone())
        })
    };
    let mut source = own();
    let mut made: Vec<&SharedSkillDocument> = Vec::new();
    for (index, by_source) in &shared.accepted {
        let Some(declaration) = by_source.get(source_uuid) else {
            continue;
        };
        match source.with_shared_document(declaration.clone()) {
            Ok(declared) => {
                source = declared;
                made.push(declaration);
            }
            Err(error) => {
                refused.push((*index, SkillResourceRefusal::Source(error.into())));
                // The refused call took the source with it: make the source
                // again with the declarations it had taken.
                source = match remake(&made) {
                    Ok(source) => source,
                    Err(error) => {
                        refused.push((*index, SkillResourceRefusal::Source(error.into())));
                        made.clear();
                        own()
                    }
                };
            }
        }
    }
    source
}

/// Check `[skills.resources]` as a configuration write states it. Nothing
/// is read from a file system: whether a plugin root, a document or a skill
/// exists is judged when a skill source lists or reads a resource.
///
/// Refused, with the key of the first such declaration: a shared document
/// that names no skill, and every declaration the filesystem skill source's
/// own constructors refuse ([`SharedSkillDocument::new`],
/// [`FilesystemSkillSource::with_shared_document`]).
pub fn validate_skill_resources(
    resources: &SkillResourcesConfig,
) -> Result<(), RefusedSkillResourceDeclaration> {
    let shared = SharedDeclarations::of(&resources.shared_documents);
    let sources: BTreeSet<&SourceUuid> = resources
        .skills
        .iter()
        .chain(
            resources
                .shared_documents
                .iter()
                .flat_map(|document| &document.skills),
        )
        .map(|key| &key.source_uuid)
        .collect();
    let mut refused = Vec::new();
    for source_uuid in sources {
        // A source over no directory: the declarations are made on it and
        // nothing is listed or read.
        let probe = || {
            FilesystemSkillSource::new_with_identity(
                PathBuf::new(),
                SkillScope::Project,
                source_uuid.clone(),
                SourceHealthThresholds::default(),
            )
        };
        let _declared = declared_source(resources, &shared, source_uuid, &probe, &mut refused);
    }
    match shared
        .refused
        .into_iter()
        .chain(refused)
        .min_by_key(|(index, _)| *index)
    {
        Some((index, refusal)) => Err(RefusedSkillResourceDeclaration::shared_document(
            index, refusal,
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use meerkat_core::skills::SkillKey;

    use super::*;

    const SOURCE: &str = "dc256086-0d2f-4f61-a307-320d4148107f";
    const OTHER_SOURCE: &str = "a93d587d-8f44-438f-8189-6e8cf549f6e7";

    fn key(source: &str, skill: &str) -> SkillKey {
        SkillKey::new(
            SourceUuid::parse(source).unwrap(),
            SkillName::parse(skill).unwrap(),
        )
    }

    fn resources(
        skills: Vec<SkillKey>,
        shared_documents: Vec<SharedSkillDocumentConfig>,
    ) -> SkillResourcesConfig {
        SkillResourcesConfig::new(skills, shared_documents)
    }

    fn refusal_of(resources: &SkillResourcesConfig) -> RefusedSkillResourceDeclaration {
        validate_skill_resources(resources).expect_err("the declaration is refused")
    }

    #[test]
    fn a_section_that_declares_nothing_is_accepted() {
        validate_skill_resources(&SkillResourcesConfig::default()).unwrap();
    }

    #[test]
    fn own_resources_and_a_shared_document_of_two_sources_are_accepted() {
        validate_skill_resources(&resources(
            vec![key(SOURCE, "alpha")],
            vec![SharedSkillDocumentConfig::new(
                "/opt/plugins/team",
                "docs/conventions.md",
                [
                    key(SOURCE, "alpha"),
                    key(SOURCE, "beta"),
                    key(OTHER_SOURCE, "gamma"),
                ],
            )],
        ))
        .unwrap();
    }

    #[test]
    fn a_plugin_root_that_is_not_absolute_is_refused_by_its_key() {
        let refused = refusal_of(&resources(
            Vec::new(),
            vec![
                SharedSkillDocumentConfig::new(
                    "/opt/plugins/team",
                    "docs/conventions.md",
                    [key(SOURCE, "alpha")],
                ),
                SharedSkillDocumentConfig::new(
                    "plugins/team",
                    "docs/glossary.md",
                    [key(SOURCE, "alpha")],
                ),
            ],
        ));
        assert_eq!(refused.key(), "skills.resources.shared_documents[1]");
        assert!(matches!(
            refused.refusal(),
            SkillResourceRefusal::Source(SkillError::Load(_))
        ));
        let text = refused.to_string();
        assert!(
            text.starts_with("skills.resources.shared_documents[1]: plugin root 'plugins/team'")
                && text.contains("absolute path"),
            "{text}"
        );
    }

    #[test]
    fn a_document_path_the_source_refuses_is_refused_by_its_key() {
        for document in [
            "../conventions.md",
            "/etc/conventions.md",
            "docs/conventions.txt",
            "docs//conventions.md",
            "docs/.hidden.md",
        ] {
            let refused = refusal_of(&resources(
                Vec::new(),
                vec![SharedSkillDocumentConfig::new(
                    "/opt/plugins/team",
                    document,
                    [key(SOURCE, "alpha")],
                )],
            ));
            assert_eq!(
                refused.key(),
                "skills.resources.shared_documents[0]",
                "{document}"
            );
            assert!(
                refused
                    .to_string()
                    .contains(&format!("shared document path '{document}' is refused")),
                "{document}: {refused}"
            );
        }
    }

    #[test]
    fn a_shared_document_that_names_no_skill_is_refused_by_its_key() {
        let refused = refusal_of(&resources(
            Vec::new(),
            vec![SharedSkillDocumentConfig::new(
                "/opt/plugins/team",
                "docs/conventions.md",
                [],
            )],
        ));
        assert_eq!(refused.key(), "skills.resources.shared_documents[0]");
        assert!(matches!(refused.refusal(), SkillResourceRefusal::NoSkill));
    }

    #[test]
    fn one_listed_name_for_two_files_of_a_skill_is_refused_at_the_second_declaration() {
        let refused = refusal_of(&resources(
            Vec::new(),
            vec![
                SharedSkillDocumentConfig::new(
                    "/opt/plugins/team",
                    "docs/conventions.md",
                    [key(SOURCE, "alpha"), key(SOURCE, "beta")],
                ),
                SharedSkillDocumentConfig::new(
                    "/opt/plugins/other",
                    "docs/conventions.md",
                    [key(SOURCE, "beta")],
                ),
            ],
        ));
        assert_eq!(refused.key(), "skills.resources.shared_documents[1]");
        let text = refused.to_string();
        assert!(
            text.contains("shared document 'shared/docs/conventions.md' is refused")
                && text.contains("skill 'beta'"),
            "{text}"
        );
    }

    #[test]
    fn the_same_document_declared_twice_and_the_same_name_in_two_sources_are_accepted() {
        validate_skill_resources(&resources(
            Vec::new(),
            vec![
                SharedSkillDocumentConfig::new(
                    "/opt/plugins/team",
                    "docs/conventions.md",
                    [key(SOURCE, "alpha")],
                ),
                // The same root and document again: its skills join.
                SharedSkillDocumentConfig::new(
                    "/opt/plugins/team",
                    "docs/conventions.md",
                    [key(SOURCE, "beta")],
                ),
                // Another root, a skill of the same name in another source:
                // two sources, so no skill has one name for two files.
                SharedSkillDocumentConfig::new(
                    "/opt/plugins/other",
                    "docs/conventions.md",
                    [key(OTHER_SOURCE, "alpha")],
                ),
            ],
        ))
        .unwrap();
    }

    #[test]
    fn a_refused_declaration_costs_the_source_no_other_declaration() {
        let declared = resources(
            vec![key(SOURCE, "alpha")],
            vec![
                SharedSkillDocumentConfig::new(
                    "/opt/plugins/team",
                    "docs/conventions.md",
                    [key(SOURCE, "alpha")],
                ),
                SharedSkillDocumentConfig::new(
                    "/opt/plugins/other",
                    "docs/conventions.md",
                    [key(SOURCE, "alpha")],
                ),
                SharedSkillDocumentConfig::new(
                    "/opt/plugins/team",
                    "docs/glossary.md",
                    [key(SOURCE, "alpha")],
                ),
            ],
        );
        let shared = SharedDeclarations::of(&declared.shared_documents);
        let source_uuid = SourceUuid::parse(SOURCE).unwrap();
        let probe = || {
            FilesystemSkillSource::new_with_identity(
                PathBuf::new(),
                SkillScope::Project,
                source_uuid.clone(),
                SourceHealthThresholds::default(),
            )
        };
        let source = || {
            let mut refused = Vec::new();
            let source = declared_source(&declared, &shared, &source_uuid, &probe, &mut refused);
            assert_eq!(
                refused.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
                [1],
                "only the second declaration is refused"
            );
            source
        };
        // The source holds a declaration exactly when the same document
        // under another plugin root is refused for the same skill.
        let under_another_root = |document: &str| {
            SharedSkillDocument::new(
                "/opt/plugins/third",
                document,
                [SkillName::parse("alpha").unwrap()],
            )
            .unwrap()
        };
        assert!(
            source()
                .with_shared_document(under_another_root("docs/conventions.md"))
                .is_err(),
            "the declaration before the refused one is held"
        );
        assert!(
            source()
                .with_shared_document(under_another_root("docs/glossary.md"))
                .is_err(),
            "the declaration after the refused one is held"
        );
        assert!(
            source()
                .with_shared_document(under_another_root("docs/unnamed.md"))
                .is_ok(),
            "a document nothing declared is free"
        );
    }
}
