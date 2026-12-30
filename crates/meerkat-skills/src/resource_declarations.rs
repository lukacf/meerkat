//! `[skills.resources]` as the declarations of a filesystem skill source.
//!
//! The configuration names skills by their keys; a filesystem skill source
//! takes the names of its own skills. This module is the one place where
//! the configuration becomes a source's declarations, and it makes them
//! with the source's own constructors
//! ([`FilesystemSkillSource::with_skill_resources`],
//! [`SharedSkillDocument::new`] and
//! [`FilesystemSkillSource::declare_shared_document`]): what a declaration
//! may say is judged there and nowhere else. A configuration write asks
//! [`validate_skill_resources`], which reads no file system; repository
//! resolution applies the same declarations to the filesystem sources it
//! builds.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use meerkat_core::skills::{SkillKey, SkillName, SkillScope, SourceHealthThresholds, SourceUuid};
use meerkat_core::skills_config::{
    SharedSkillDocumentConfig, SkillResourceRefusalReason, SkillResourcesConfig,
};

use crate::source::{
    FilesystemSkillSource, SharedSkillDocument, SharedSkillDocumentError,
    SharedSkillDocumentRefusal,
};

/// Why a declaration of `[skills.resources]` is refused.
#[derive(Debug)]
#[non_exhaustive]
pub enum SkillResourceRefusal {
    /// A shared document names no skill, so it would grant nothing.
    NoSkill,
    /// The filesystem skill source refuses the declaration. The rule that
    /// refused it is the error's [`SharedSkillDocumentError::kind`]: a
    /// plugin root that is not absolute, a document path that is no
    /// relative path of plain names to a Markdown file, one listed name
    /// that would stand for two files of a skill, or more shared documents
    /// than one skill is served.
    Source(SharedSkillDocumentError),
}

impl SkillResourceRefusal {
    /// The reason code of the refusal, as a surface reports it: `no_skill`,
    /// or the code of the rule by which the filesystem skill source refused
    /// the declaration. It is read from the typed cause, never from a text.
    pub fn reason(&self) -> SkillResourceRefusalReason {
        match self {
            Self::NoSkill => SkillResourceRefusalReason::NoSkill,
            // Every rule of the source has a code: a rule the source gains
            // does not compile here until it has one.
            Self::Source(error) => match error.kind() {
                SharedSkillDocumentRefusal::PluginRootNotAbsolute => {
                    SkillResourceRefusalReason::PluginRootNotAbsolute
                }
                SharedSkillDocumentRefusal::DocumentPath => {
                    SkillResourceRefusalReason::DocumentPathRefused
                }
                SharedSkillDocumentRefusal::NameForTwoFiles => {
                    SkillResourceRefusalReason::ListingNameTaken
                }
                SharedSkillDocumentRefusal::TooManyDocuments => {
                    SkillResourceRefusalReason::TooManySharedDocuments
                }
            },
        }
    }
}

impl fmt::Display for SkillResourceRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSkill => f.write_str("it names no skill that may read the document"),
            // The source's own words.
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

    /// The reason code of the refusal ([`SkillResourceRefusal::reason`]).
    pub fn reason(&self) -> SkillResourceRefusalReason {
        self.refusal.reason()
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
                    .map_err(SkillResourceRefusal::Source)
            })
            .collect()
    }
}

/// `source`, the filesystem source of `source_uuid`, with what `resources`
/// declares for its skills: the skills named for their own resources, then
/// each shared document in the order of the configuration. A shared
/// document the source refuses is added to `refused` and costs nothing
/// else: the source keeps every declaration made before it and takes the
/// ones after it.
fn declared_source(
    resources: &SkillResourcesConfig,
    shared: &SharedDeclarations,
    source_uuid: &SourceUuid,
    source: FilesystemSkillSource,
    refused: &mut Vec<(usize, SkillResourceRefusal)>,
) -> FilesystemSkillSource {
    let mut source = source.with_skill_resources(
        resources
            .skills
            .iter()
            .filter(|key| key.source_uuid == *source_uuid)
            .map(|key| key.skill_name.clone()),
    );
    for (index, by_source) in &shared.accepted {
        let Some(declaration) = by_source.get(source_uuid) else {
            continue;
        };
        if let Err(error) = source.declare_shared_document(declaration.clone()) {
            refused.push((*index, SkillResourceRefusal::Source(error)));
        }
    }
    source
}

/// A filesystem source over no directory with the source id `source_uuid`:
/// declarations are made on it, and nothing is listed or read.
fn probe_source(source_uuid: &SourceUuid) -> FilesystemSkillSource {
    FilesystemSkillSource::new_with_identity(
        PathBuf::new(),
        SkillScope::Project,
        source_uuid.clone(),
        SourceHealthThresholds::default(),
    )
}

/// The source ids the keys of `resources` name.
fn named_sources(resources: &SkillResourcesConfig) -> BTreeSet<&SourceUuid> {
    resources
        .skills
        .iter()
        .chain(
            resources
                .shared_documents
                .iter()
                .flat_map(|document| &document.skills),
        )
        .map(|key| &key.source_uuid)
        .collect()
}

/// Check `[skills.resources]` as a configuration write states it. Nothing
/// is read from a file system: whether a plugin root, a document or a skill
/// exists is judged when a skill source lists or reads a resource.
///
/// Refused, with the key of the first such declaration: a shared document
/// that names no skill, and every declaration the filesystem skill source's
/// own constructors refuse ([`SharedSkillDocument::new`],
/// [`FilesystemSkillSource::declare_shared_document`]).
pub fn validate_skill_resources(
    resources: &SkillResourcesConfig,
) -> Result<(), RefusedSkillResourceDeclaration> {
    let shared = SharedDeclarations::of(&resources.shared_documents);
    let mut refused = Vec::new();
    for source_uuid in named_sources(resources) {
        let _declared = declared_source(
            resources,
            &shared,
            source_uuid,
            probe_source(source_uuid),
            &mut refused,
        );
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

/// What `[skills.resources]` grants, as the filesystem skill source's own
/// constructors take it: the skills named for their own resources and, for
/// each shared document a source takes, the skills that read it. A
/// declaration that is refused grants nothing, so of two shared documents
/// that would give one skill one listed name for two files only the earlier
/// one is a grant. Nothing is read from a file system: whether a source, a
/// skill or a document exists is not asked.
///
/// A host that lets a writer narrow the section and not widen it compares
/// two configurations by what they grant ([`Self::is_within`]), not by
/// their declarations: taking a declaration away can bring another one,
/// refused until then, into force.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillResourceGrants {
    /// The skills that list and read their own resources.
    own: BTreeSet<(SourceUuid, SkillName)>,
    /// For each shared document a source takes: the plugin root and the
    /// document as they are declared, and a skill that reads it.
    shared: BTreeSet<(String, String, SourceUuid, SkillName)>,
}

impl SkillResourceGrants {
    /// What `resources` grants.
    pub fn of(resources: &SkillResourcesConfig) -> Self {
        let shared = SharedDeclarations::of(&resources.shared_documents);
        let mut grants = Self {
            own: resources
                .skills
                .iter()
                .map(|key| (key.source_uuid.clone(), key.skill_name.clone()))
                .collect(),
            shared: BTreeSet::new(),
        };
        for source_uuid in named_sources(resources) {
            // The declarations as the source of this id takes them.
            let mut refused = Vec::new();
            let _declared = declared_source(
                resources,
                &shared,
                source_uuid,
                probe_source(source_uuid),
                &mut refused,
            );
            for (index, by_source) in &shared.accepted {
                if !by_source.contains_key(source_uuid)
                    || refused
                        .iter()
                        .any(|(refused_index, _)| refused_index == index)
                {
                    continue;
                }
                let document = &resources.shared_documents[*index];
                for key in &document.skills {
                    if key.source_uuid == *source_uuid {
                        grants.shared.insert((
                            document.plugin_root.clone(),
                            document.document.clone(),
                            key.source_uuid.clone(),
                            key.skill_name.clone(),
                        ));
                    }
                }
            }
        }
        grants
    }

    /// Whether everything `self` grants is granted by `other` too: `self`
    /// is `other` kept as it is, or narrowed.
    pub fn is_within(&self, other: &Self) -> bool {
        self.own.is_subset(&other.own) && self.shared.is_subset(&other.shared)
    }

    /// The source ids whose skills are granted something. A grant follows
    /// its source id: whoever decides which directory the filesystem source
    /// of one of these ids is built over decides where the granted skills,
    /// and their own resources, are read from.
    pub fn sources(&self) -> BTreeSet<&SourceUuid> {
        self.own
            .iter()
            .map(|(source_uuid, _)| source_uuid)
            .chain(self.shared.iter().map(|(_, _, source_uuid, _)| source_uuid))
            .collect()
    }
}

/// `[skills.resources]` as repository resolution applies it to the
/// filesystem sources it builds.
///
/// A declaration reaches the filesystem source whose source id its keys
/// name. One that cannot be applied is logged by its configuration key and
/// dropped: it fails no resolution, and every other repository, skill and
/// declaration is served as without it.
pub(crate) struct SkillResourceDeclarations<'c> {
    resources: &'c SkillResourcesConfig,
    shared: SharedDeclarations,
    /// The source ids of the filesystem sources that were composed.
    composed: BTreeSet<SourceUuid>,
}

impl<'c> SkillResourceDeclarations<'c> {
    /// What `resources` declares. A shared document that no source is asked
    /// about (it names no skill, or the source's constructor refuses its
    /// plugin root or its path) is logged here.
    pub(crate) fn of(resources: &'c SkillResourcesConfig) -> Self {
        let shared = SharedDeclarations::of(&resources.shared_documents);
        for (index, refusal) in &shared.refused {
            warn_refused(*index, refusal);
        }
        Self {
            resources,
            shared,
            composed: BTreeSet::new(),
        }
    }

    /// `source`, the composed filesystem source of `source_uuid`, with what
    /// the configuration declares for its skills. A shared document the
    /// source refuses is logged; the source keeps everything else.
    pub(crate) fn declare(
        &mut self,
        source_uuid: &SourceUuid,
        source: FilesystemSkillSource,
    ) -> FilesystemSkillSource {
        self.composed.insert(source_uuid.clone());
        let mut refused = Vec::new();
        let source = declared_source(
            self.resources,
            &self.shared,
            source_uuid,
            source,
            &mut refused,
        );
        for (index, refusal) in &refused {
            warn_refused(*index, refusal);
        }
        source
    }

    /// Log each key whose source id is that of no filesystem source that
    /// was composed (no such repository is configured, it is no filesystem
    /// repository, or the host refuses its directory): nothing is served
    /// for it.
    pub(crate) fn warn_unserved(&self) {
        let unserved = |declaration: fmt::Arguments<'_>, key: &SkillKey| {
            if !self.composed.contains(&key.source_uuid) {
                tracing::warn!(
                    %declaration,
                    %key,
                    "skill resource declaration names a skill of no filesystem skill source \
                     that is composed: nothing is served for it"
                );
            }
        };
        for (index, key) in self.resources.skills.iter().enumerate() {
            unserved(format_args!("skills.resources.skills[{index}]"), key);
        }
        for (index, _) in &self.shared.accepted {
            for key in &self.resources.shared_documents[*index].skills {
                unserved(
                    format_args!("skills.resources.shared_documents[{index}]"),
                    key,
                );
            }
        }
    }
}

/// Log a shared document that is not declared on a source, by its
/// configuration key.
fn warn_refused(index: usize, refusal: &SkillResourceRefusal) {
    tracing::warn!(
        declaration = %format_args!("skills.resources.shared_documents[{index}]"),
        reason = %refusal,
        "skill resource declaration refused: its document is not served, and every other \
         declaration is"
    );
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
            SkillResourceRefusal::Source(error)
                if error.kind() == SharedSkillDocumentRefusal::PluginRootNotAbsolute
        ));
        assert_eq!(
            refused.reason(),
            SkillResourceRefusalReason::PluginRootNotAbsolute
        );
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
            assert_eq!(
                refused.reason(),
                SkillResourceRefusalReason::DocumentPathRefused,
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
        assert_eq!(refused.reason(), SkillResourceRefusalReason::NoSkill);
    }

    #[test]
    fn more_shared_documents_than_one_skill_is_served_are_refused_at_the_first_too_many() {
        // One skill is served no more shared documents than the source's
        // bound; the declarations up to it are taken.
        let bound = crate::source::filesystem::MAX_SKILL_RESOURCES;
        let documents = |count: usize| {
            (0..count)
                .map(|index| {
                    SharedSkillDocumentConfig::new(
                        "/opt/plugins/team",
                        format!("docs/part-{index}.md"),
                        [key(SOURCE, "alpha")],
                    )
                })
                .collect::<Vec<_>>()
        };
        validate_skill_resources(&resources(Vec::new(), documents(bound))).unwrap();
        let refused = refusal_of(&resources(Vec::new(), documents(bound + 1)));
        assert_eq!(
            refused.key(),
            format!("skills.resources.shared_documents[{bound}]")
        );
        assert_eq!(
            refused.reason(),
            SkillResourceRefusalReason::TooManySharedDocuments
        );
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
        assert_eq!(
            refused.reason(),
            SkillResourceRefusalReason::ListingNameTaken
        );
        let text = refused.to_string();
        assert!(
            text.contains("shared document 'shared/docs/conventions.md' is refused")
                && text.contains("skill 'beta'"),
            "{text}"
        );
    }

    /// Of several wrong declarations the first one is named, whichever
    /// check refuses each.
    #[test]
    fn of_several_refused_declarations_the_first_is_named() {
        // The second declaration is refused by the source when it is
        // declared (one listed name for two files), the third by the
        // document's own constructor (a plugin root that is not absolute).
        let refused = refusal_of(&resources(
            Vec::new(),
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
                    "plugins/team",
                    "docs/glossary.md",
                    [key(SOURCE, "alpha")],
                ),
            ],
        ));
        assert_eq!(refused.key(), "skills.resources.shared_documents[1]");
        assert_eq!(
            refused.reason(),
            SkillResourceRefusalReason::ListingNameTaken
        );

        // The first declaration names no skill, the second has a plugin
        // root that is not absolute.
        let refused = refusal_of(&resources(
            Vec::new(),
            vec![
                SharedSkillDocumentConfig::new("/opt/plugins/team", "docs/conventions.md", []),
                SharedSkillDocumentConfig::new(
                    "plugins/team",
                    "docs/glossary.md",
                    [key(SOURCE, "alpha")],
                ),
            ],
        ));
        assert_eq!(refused.key(), "skills.resources.shared_documents[0]");
        assert_eq!(refused.reason(), SkillResourceRefusalReason::NoSkill);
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
    fn grants_are_what_the_sources_take_and_narrowing_stays_within_them() {
        let alpha = || key(SOURCE, "alpha");
        let beta = || key(SOURCE, "beta");
        let conventions = |plugin_root: &str, skills: Vec<SkillKey>| {
            SharedSkillDocumentConfig::new(plugin_root, "docs/conventions.md", skills)
        };
        let granted = SkillResourceGrants::of(&resources(
            vec![alpha()],
            vec![conventions("/opt/plugins/team", vec![alpha(), beta()])],
        ));
        assert!(granted.is_within(&granted), "the same section is within");
        assert_eq!(
            granted.sources(),
            BTreeSet::from([&SourceUuid::parse(SOURCE).unwrap()]),
            "the grants name one source"
        );
        assert!(SkillResourceGrants::default().sources().is_empty());
        // The same grants in another order, and the document's skills in
        // two declarations.
        let rewritten = resources(
            vec![alpha()],
            vec![
                conventions("/opt/plugins/team", vec![beta()]),
                conventions("/opt/plugins/team", vec![alpha()]),
            ],
        );
        assert_eq!(SkillResourceGrants::of(&rewritten), granted);
        // Narrowed: a skill fewer for the document, no own resources.
        let narrowed = SkillResourceGrants::of(&resources(
            Vec::new(),
            vec![conventions("/opt/plugins/team", vec![alpha()])],
        ));
        assert!(narrowed.is_within(&granted));
        assert!(!granted.is_within(&narrowed));
        assert!(SkillResourceGrants::of(&SkillResourcesConfig::default()).is_within(&granted));
        // Widened: one more skill, another document, another plugin root, a
        // skill of the same name in another source.
        for widened in [
            resources(vec![alpha(), beta()], Vec::new()),
            resources(
                Vec::new(),
                vec![SharedSkillDocumentConfig::new(
                    "/opt/plugins/team",
                    "docs/glossary.md",
                    [alpha()],
                )],
            ),
            resources(
                Vec::new(),
                vec![conventions("/opt/plugins/other", vec![alpha()])],
            ),
            resources(vec![key(OTHER_SOURCE, "alpha")], Vec::new()),
        ] {
            assert!(
                !SkillResourceGrants::of(&widened).is_within(&granted),
                "{widened:?}"
            );
        }
    }

    #[test]
    fn a_refused_declaration_grants_nothing_until_the_one_before_it_is_taken_away() {
        let conventions = |plugin_root: &str| {
            SharedSkillDocumentConfig::new(
                plugin_root,
                "docs/conventions.md",
                [key(SOURCE, "alpha")],
            )
        };
        let grants = |documents: Vec<SharedSkillDocumentConfig>| {
            SkillResourceGrants::of(&resources(Vec::new(), documents))
        };
        // One listed name for two files of `alpha`: the second is refused.
        let granted = grants(vec![
            conventions("/opt/plugins/first"),
            conventions("/opt/plugins/second"),
        ]);
        let first = grants(vec![conventions("/opt/plugins/first")]);
        let second = grants(vec![conventions("/opt/plugins/second")]);
        assert_eq!(granted, first, "only the first is a grant");
        // Taking the refused one away keeps the grants; taking the first
        // away brings the second into force, which the grants did not hold.
        assert!(first.is_within(&granted));
        assert!(!second.is_within(&granted));
        // A document refused before a source is asked grants nothing.
        assert_eq!(
            grants(vec![
                conventions("plugins/team"),
                SharedSkillDocumentConfig::new("/opt/plugins/team", "docs/conventions.md", []),
            ]),
            SkillResourceGrants::default()
        );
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
        let source = || {
            let mut refused = Vec::new();
            let source = declared_source(
                &declared,
                &shared,
                &source_uuid,
                probe_source(&source_uuid),
                &mut refused,
            );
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
