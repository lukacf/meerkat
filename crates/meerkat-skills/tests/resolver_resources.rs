//! Skill resources declared in configuration (`[skills.resources]`), as
//! repository resolution applies them to the filesystem sources it builds.
//!
//! A declaration names skills by their keys. It reaches the filesystem
//! source whose source id the key names: a configured `filesystem`
//! repository, or the project skills directory. These rows state what such
//! a source then serves through the composed source, what it still refuses,
//! and that a declaration which cannot be applied is logged and costs
//! nothing else.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use meerkat_core::skills::{
    SkillArtifact, SkillArtifactContent, SkillError, SkillFilter, SkillKey, SkillName, SkillSource,
    SourceUuid,
};
use meerkat_core::skills_config::{
    SharedSkillDocumentConfig, SkillRepoTransport, SkillRepositoryConfig, SkillResourcesConfig,
    SkillsConfig,
};
use meerkat_skills::{
    CompositeSkillSource, SkillHostBoundary, resolve_repositories_with_roots,
    resolve_repositories_with_roots_trusting,
};

/// The source id of the plugin's skills repository.
const TEAM: &str = "dc256086-0d2f-4f61-a307-320d4148107f";
/// The source id of a second configured repository.
const OTHER: &str = "a93d587d-8f44-438f-8189-6e8cf549f6e7";
/// A source id no repository of a configuration carries.
const ABSENT: &str = "e8df561d-d38f-4242-af55-3a6efb34c950";

const GUIDE: &str = "# Guide\n\nthe skill's own reference\n";
const CONVENTIONS: &str = "# Conventions\n\nread by two skills\n";

fn write_skill(root: &Path, skill: &str) {
    let dir = root.join(skill);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {skill}\ndescription: {skill}\n---\nBody of {skill}.\n"),
    )
    .unwrap();
}

/// Writes one file into the `references` directory of an installed skill.
fn write_reference(root: &Path, skill: &str, name: &str, content: &str) {
    let dir = root.join(skill).join("references");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), content).unwrap();
}

fn key(source: &str, skill: &str) -> SkillKey {
    SkillKey::new(
        SourceUuid::parse(source).unwrap(),
        SkillName::parse(skill).unwrap(),
    )
}

fn project_key(skill: &str) -> SkillKey {
    SkillKey::new(
        SourceUuid::project_local(),
        SkillName::parse(skill).unwrap(),
    )
}

fn fs_repo(name: &str, source: &str, path: &Path) -> SkillRepositoryConfig {
    SkillRepositoryConfig {
        name: name.to_string(),
        source_uuid: SourceUuid::parse(source).unwrap(),
        transport: SkillRepoTransport::Filesystem {
            path: path.display().to_string(),
        },
    }
}

fn skills_config(
    repositories: Vec<SkillRepositoryConfig>,
    resources: SkillResourcesConfig,
) -> SkillsConfig {
    SkillsConfig {
        repositories,
        resources,
        ..SkillsConfig::default()
    }
}

/// A plugin directory: its skills in `<plugin>/skills/<skill>/`, its other
/// files anywhere else under the plugin root.
struct Plugin {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Plugin {
    fn new(skills: &[&str]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("plugin");
        for skill in skills {
            write_skill(&root.join("skills"), skill);
        }
        Self { _tmp: tmp, root }
    }

    /// The directory the plugin's skills repository is configured over.
    fn skills(&self) -> PathBuf {
        self.root.join("skills")
    }

    /// Writes one file of the plugin, by its path inside the plugin root.
    fn write(&self, path: &str, content: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// The plugin's skills as a configured filesystem repository.
    fn repository(&self) -> SkillRepositoryConfig {
        fs_repo("team", TEAM, &self.skills())
    }

    /// The configuration's declaration of `document` of this plugin.
    fn shared(&self, document: &str, skills: &[SkillKey]) -> SharedSkillDocumentConfig {
        SharedSkillDocumentConfig::new(
            self.root.display().to_string(),
            document,
            skills.iter().cloned(),
        )
    }
}

async fn resolve(config: &SkillsConfig, context_root: Option<&Path>) -> CompositeSkillSource {
    resolve_repositories_with_roots(config, context_root, None, None)
        .await
        .expect("resolution never fails for a resource declaration")
        .expect("enabled configuration")
}

fn markdown(path: &str, content: &str) -> SkillArtifact {
    SkillArtifact {
        path: path.to_string(),
        mime_type: "text/markdown".to_string(),
        byte_length: content.len(),
    }
}

/// `key` lists exactly `listed`, and each listed path reads its content.
async fn assert_serves(composite: &CompositeSkillSource, key: &SkillKey, listed: &[(&str, &str)]) {
    assert_eq!(
        composite.list_artifacts(key).await.unwrap(),
        listed
            .iter()
            .map(|(path, content)| markdown(path, content))
            .collect::<Vec<_>>(),
        "listing of {key}"
    );
    for (path, content) in listed {
        assert_eq!(
            composite.read_artifact(key, path).await.unwrap(),
            SkillArtifactContent {
                path: (*path).to_string(),
                mime_type: "text/markdown".to_string(),
                content: (*content).to_string(),
            },
            "read of {path} under {key}"
        );
    }
}

/// The listing of `key` and a read of `path` are the typed not found, as
/// in a composition that serves no resources.
async fn assert_not_found(composite: &CompositeSkillSource, key: &SkillKey, path: &str) {
    match composite.list_artifacts(key).await {
        Err(SkillError::NotFound { key: missing }) => assert_eq!(&missing, key),
        other => panic!("the listing of {key} must be the typed not found; got {other:?}"),
    }
    match composite.read_artifact(key, path).await {
        Err(SkillError::NotFound { key: missing }) => assert_eq!(&missing, key),
        other => panic!("a read of {key} must be the typed not found; got {other:?}"),
    }
}

/// The skill names the composition lists.
async fn listed_skills(composite: &CompositeSkillSource) -> Vec<String> {
    let mut names: Vec<String> = composite
        .list(&SkillFilter::default())
        .await
        .unwrap()
        .into_iter()
        .map(|descriptor| descriptor.key.skill_name.as_str().to_owned())
        .collect();
    names.sort();
    names
}

/// The warnings logged while the guard is held, each as its message and
/// fields in one line.
struct Warnings {
    lines: Arc<Mutex<Vec<String>>>,
    _guard: tracing::subscriber::DefaultGuard,
}

impl Warnings {
    fn capture() -> Self {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let guard = tracing::subscriber::set_default(WarningLog(Arc::clone(&lines)));
        Self {
            lines,
            _guard: guard,
        }
    }

    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    /// The one warning whose text holds every one of `parts`.
    fn assert_one_names(&self, parts: &[&str]) {
        let lines = self.lines();
        let naming = lines
            .iter()
            .filter(|line| parts.iter().all(|part| line.contains(part)))
            .count();
        assert_eq!(naming, 1, "one warning names {parts:?}; logged: {lines:#?}");
    }
}

struct WarningLog(Arc<Mutex<Vec<String>>>);

impl tracing::Subscriber for WarningLog {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::WARN
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct Line(String);
        impl tracing::field::Visit for Line {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                use std::fmt::Write as _;
                let _ = write!(self.0, "{}={value:?} ", field.name());
            }
        }
        let mut line = Line(String::new());
        event.record(&mut line);
        self.0.lock().unwrap().push(line.0);
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// A configuration that declares nothing serves nothing, whatever lies on
/// disk: the answers of a release without the section.
#[tokio::test]
async fn a_configuration_that_declares_nothing_serves_no_resource() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    write_reference(&plugin.skills(), "alpha", "guide.md", GUIDE);
    plugin.write("docs/conventions.md", CONVENTIONS);
    let config = skills_config(vec![plugin.repository()], SkillResourcesConfig::default());
    assert!(config.resources.is_empty());

    let warnings = Warnings::capture();
    let composite = resolve(&config, None).await;
    assert_eq!(listed_skills(&composite).await, ["alpha", "beta"]);
    for skill in ["alpha", "beta"] {
        assert_not_found(&composite, &key(TEAM, skill), "references/guide.md").await;
        assert_not_found(&composite, &key(TEAM, skill), "shared/docs/conventions.md").await;
    }
    assert_eq!(warnings.lines(), Vec::<String>::new());
}

/// A skill the configuration names for its own resources lists and reads
/// the Markdown of its `references` directory through the composed source.
/// A skill of the same repository that it does not name is refused as
/// before.
#[tokio::test]
async fn a_named_skill_of_a_configured_repository_serves_its_own_resources() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    write_reference(&plugin.skills(), "alpha", "guide.md", GUIDE);
    write_reference(&plugin.skills(), "beta", "guide.md", GUIDE);
    let config = skills_config(
        vec![plugin.repository()],
        SkillResourcesConfig::new([key(TEAM, "alpha")], []),
    );

    let warnings = Warnings::capture();
    let composite = resolve(&config, None).await;
    assert_serves(
        &composite,
        &key(TEAM, "alpha"),
        &[("references/guide.md", GUIDE)],
    )
    .await;
    assert_not_found(&composite, &key(TEAM, "beta"), "references/guide.md").await;
    assert_eq!(warnings.lines(), Vec::<String>::new());
}

/// The project skills directory is a filesystem source with a fixed source
/// id: a declaration that names a key of that id reaches it.
#[tokio::test]
async fn a_named_skill_of_the_project_skills_directory_serves_its_own_resources() {
    let project = tempfile::tempdir().unwrap();
    let skills = project.path().join(".rkat").join("skills");
    write_skill(&skills, "alpha");
    write_skill(&skills, "beta");
    write_reference(&skills, "alpha", "guide.md", GUIDE);
    write_reference(&skills, "beta", "guide.md", GUIDE);
    let config = skills_config(
        Vec::new(),
        SkillResourcesConfig::new([project_key("alpha")], []),
    );

    let composite = resolve(&config, Some(project.path())).await;
    assert_serves(
        &composite,
        &project_key("alpha"),
        &[("references/guide.md", GUIDE)],
    )
    .await;
    assert_not_found(&composite, &project_key("beta"), "references/guide.md").await;
}

/// A shared document is listed and read under the key of each skill its
/// declaration names, and under no other key of the same repository.
#[tokio::test]
async fn a_shared_document_is_listed_and_read_under_each_named_key() {
    let plugin = Plugin::new(&["alpha", "beta", "gamma"]);
    plugin.write("docs/conventions.md", CONVENTIONS);
    let config = skills_config(
        vec![plugin.repository()],
        SkillResourcesConfig::new(
            [],
            [plugin.shared(
                "docs/conventions.md",
                &[key(TEAM, "alpha"), key(TEAM, "beta")],
            )],
        ),
    );

    let warnings = Warnings::capture();
    let composite = resolve(&config, None).await;
    for skill in ["alpha", "beta"] {
        assert_serves(
            &composite,
            &key(TEAM, skill),
            &[("shared/docs/conventions.md", CONVENTIONS)],
        )
        .await;
    }
    assert_not_found(
        &composite,
        &key(TEAM, "gamma"),
        "shared/docs/conventions.md",
    )
    .await;
    assert_eq!(warnings.lines(), Vec::<String>::new());
}

/// Two declarations of one plugin root and document, as the declarations
/// of a parent realm and of a child realm fold: each names another skill,
/// and the skills of both are served the document, once each.
#[tokio::test]
async fn two_declarations_of_one_document_serve_the_skills_of_both() {
    let plugin = Plugin::new(&["alpha", "beta", "gamma"]);
    plugin.write("docs/conventions.md", CONVENTIONS);
    let config = skills_config(
        vec![plugin.repository()],
        SkillResourcesConfig::new(
            [],
            [
                plugin.shared("docs/conventions.md", &[key(TEAM, "alpha")]),
                plugin.shared("docs/conventions.md", &[key(TEAM, "beta")]),
                // The first declaration again: nothing is listed twice.
                plugin.shared("docs/conventions.md", &[key(TEAM, "alpha")]),
            ],
        ),
    );

    let warnings = Warnings::capture();
    let composite = resolve(&config, None).await;
    for skill in ["alpha", "beta"] {
        assert_serves(
            &composite,
            &key(TEAM, skill),
            &[("shared/docs/conventions.md", CONVENTIONS)],
        )
        .await;
    }
    assert_not_found(
        &composite,
        &key(TEAM, "gamma"),
        "shared/docs/conventions.md",
    )
    .await;
    assert_eq!(warnings.lines(), Vec::<String>::new());
}

/// A skill named for its own resources and in a shared document lists
/// both: its own first, then the shared document.
#[tokio::test]
async fn own_resources_and_a_shared_document_are_listed_together() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    write_reference(&plugin.skills(), "alpha", "guide.md", GUIDE);
    plugin.write("docs/conventions.md", CONVENTIONS);
    let config = skills_config(
        vec![plugin.repository()],
        SkillResourcesConfig::new(
            [key(TEAM, "alpha")],
            [plugin.shared(
                "docs/conventions.md",
                &[key(TEAM, "alpha"), key(TEAM, "beta")],
            )],
        ),
    );

    let composite = resolve(&config, None).await;
    assert_serves(
        &composite,
        &key(TEAM, "alpha"),
        &[
            ("references/guide.md", GUIDE),
            ("shared/docs/conventions.md", CONVENTIONS),
        ],
    )
    .await;
    assert_serves(
        &composite,
        &key(TEAM, "beta"),
        &[("shared/docs/conventions.md", CONVENTIONS)],
    )
    .await;
}

/// A shared document whose skills sit in two configured repositories of
/// one plugin is served to each of them under its own key.
#[tokio::test]
async fn a_shared_document_reaches_the_skills_of_two_repositories_of_one_plugin() {
    let plugin = Plugin::new(&["alpha"]);
    let second = plugin.root.join("more-skills");
    write_skill(&second, "delta");
    plugin.write("docs/conventions.md", CONVENTIONS);
    let config = skills_config(
        vec![plugin.repository(), fs_repo("more", OTHER, &second)],
        SkillResourcesConfig::new(
            [],
            [plugin.shared(
                "docs/conventions.md",
                &[key(TEAM, "alpha"), key(OTHER, "delta")],
            )],
        ),
    );

    let composite = resolve(&config, None).await;
    for served in [key(TEAM, "alpha"), key(OTHER, "delta")] {
        assert_serves(
            &composite,
            &served,
            &[("shared/docs/conventions.md", CONVENTIONS)],
        )
        .await;
    }
}

/// A key that names no filesystem source of the composition is served
/// nothing and is logged by its key. The same skill name in a source that
/// is composed is not served by it, and the declarations that do name a
/// composed source are served.
#[tokio::test]
async fn a_key_of_no_filesystem_source_is_logged_and_served_nothing() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    write_reference(&plugin.skills(), "alpha", "guide.md", GUIDE);
    write_reference(&plugin.skills(), "beta", "guide.md", GUIDE);
    plugin.write("docs/conventions.md", CONVENTIONS);
    let embedded = SkillKey::new(SourceUuid::builtin(), SkillName::parse("beta").unwrap());
    let config = skills_config(
        vec![plugin.repository()],
        SkillResourcesConfig::new(
            [key(TEAM, "alpha"), key(ABSENT, "beta"), embedded.clone()],
            [plugin.shared(
                "docs/conventions.md",
                &[key(TEAM, "alpha"), key(ABSENT, "beta")],
            )],
        ),
    );

    let warnings = Warnings::capture();
    let composite = resolve(&config, None).await;
    assert_serves(
        &composite,
        &key(TEAM, "alpha"),
        &[
            ("references/guide.md", GUIDE),
            ("shared/docs/conventions.md", CONVENTIONS),
        ],
    )
    .await;
    // `beta` exists in the composed repository, under another source id.
    assert_not_found(&composite, &key(TEAM, "beta"), "references/guide.md").await;
    assert_not_found(&composite, &key(ABSENT, "beta"), "references/guide.md").await;
    assert_not_found(&composite, &embedded, "references/guide.md").await;

    let absent = key(ABSENT, "beta").to_string();
    warnings.assert_one_names(&["skills.resources.skills[1]", &absent]);
    warnings.assert_one_names(&["skills.resources.skills[2]", &embedded.to_string()]);
    warnings.assert_one_names(&["skills.resources.shared_documents[0]", &absent]);
    assert_eq!(warnings.lines().len(), 3, "{:#?}", warnings.lines());
}

/// A declaration the source's constructors refuse is logged by its
/// configuration key and dropped. Resolution succeeds, and every other
/// repository, skill and resource answers as without it.
#[tokio::test]
async fn a_refused_declaration_is_logged_and_costs_nothing_else() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    write_reference(&plugin.skills(), "alpha", "guide.md", GUIDE);
    plugin.write("docs/conventions.md", CONVENTIONS);
    plugin.write("docs/glossary.md", "# Glossary\n");
    let alpha = [key(TEAM, "alpha")];
    let mut relative_root = plugin.shared("docs/conventions.md", &alpha);
    relative_root.plugin_root = "plugin".to_string();
    let config = skills_config(
        vec![plugin.repository()],
        SkillResourcesConfig::new(
            [key(TEAM, "alpha")],
            [
                // 0: a plugin root that is not absolute.
                relative_root,
                // 1: a path that leaves the plugin root by its spelling.
                plugin.shared("../conventions.md", &alpha),
                // 2: a document that names no skill.
                plugin.shared("docs/glossary.md", &[]),
                // 3: served.
                plugin.shared("docs/conventions.md", &alpha),
                // 4: the listed name of 3 for a file of another root.
                SharedSkillDocumentConfig::new(
                    plugin.skills().display().to_string(),
                    "docs/conventions.md",
                    alpha.iter().cloned(),
                ),
                // 5: served, after the refused ones.
                plugin.shared("docs/glossary.md", &[key(TEAM, "beta")]),
            ],
        ),
    );

    let warnings = Warnings::capture();
    let composite = resolve(&config, None).await;
    assert_eq!(listed_skills(&composite).await, ["alpha", "beta"]);
    assert_serves(
        &composite,
        &key(TEAM, "alpha"),
        &[
            ("references/guide.md", GUIDE),
            ("shared/docs/conventions.md", CONVENTIONS),
        ],
    )
    .await;
    assert_serves(
        &composite,
        &key(TEAM, "beta"),
        &[("shared/docs/glossary.md", "# Glossary\n")],
    )
    .await;

    warnings.assert_one_names(&["skills.resources.shared_documents[0]", "absolute path"]);
    warnings.assert_one_names(&[
        "skills.resources.shared_documents[1]",
        "shared document path '../conventions.md' is refused",
    ]);
    warnings.assert_one_names(&["skills.resources.shared_documents[2]", "names no skill"]);
    warnings.assert_one_names(&[
        "skills.resources.shared_documents[4]",
        "shared document 'shared/docs/conventions.md' is refused",
    ]);
    assert_eq!(warnings.lines().len(), 4, "{:#?}", warnings.lines());
}

/// A repository the host does not trust is not composed, so a declaration
/// for one of its skills is served nothing and logged by its key; the
/// trusted repository's declaration is served.
#[tokio::test]
async fn a_declaration_for_a_repository_the_host_refuses_is_served_nothing() {
    let plugin = Plugin::new(&["alpha"]);
    write_reference(&plugin.skills(), "alpha", "guide.md", GUIDE);
    let untrusted = plugin.root.join("untrusted-skills");
    write_skill(&untrusted, "planted");
    write_reference(&untrusted, "planted", "guide.md", GUIDE);
    let config = skills_config(
        vec![plugin.repository(), fs_repo("untrusted", OTHER, &untrusted)],
        SkillResourcesConfig::new([key(TEAM, "alpha"), key(OTHER, "planted")], []),
    );

    let warnings = Warnings::capture();
    let composite = resolve_repositories_with_roots_trusting(
        &config,
        None,
        None,
        None,
        &SkillHostBoundary::trusted_host().with_untrusted_paths({
            let untrusted = untrusted.clone();
            Arc::new(move |path: &Path, _| path == untrusted.as_path())
        }),
    )
    .await
    .unwrap()
    .expect("enabled configuration");

    assert_eq!(listed_skills(&composite).await, ["alpha"]);
    assert_serves(
        &composite,
        &key(TEAM, "alpha"),
        &[("references/guide.md", GUIDE)],
    )
    .await;
    assert_not_found(&composite, &key(OTHER, "planted"), "references/guide.md").await;
    warnings.assert_one_names(&[
        "skills.resources.skills[1]",
        &key(OTHER, "planted").to_string(),
    ]);
}

/// The grant is the declared one and no wider through the composed source:
/// only the listed names read, and a path that leaves the skill or the
/// plugin by its spelling is refused.
#[tokio::test]
async fn only_the_listed_names_are_read_through_the_composed_source() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    write_reference(&plugin.skills(), "alpha", "guide.md", GUIDE);
    write_reference(&plugin.skills(), "beta", "private.md", "# Private\n");
    plugin.write("docs/conventions.md", CONVENTIONS);
    plugin.write("docs/undeclared.md", "# Undeclared\n");
    let config = skills_config(
        vec![plugin.repository()],
        SkillResourcesConfig::new(
            [key(TEAM, "alpha")],
            [plugin.shared("docs/conventions.md", &[key(TEAM, "alpha")])],
        ),
    );

    let composite = resolve(&config, None).await;
    let alpha = key(TEAM, "alpha");
    for path in [
        "shared/docs/undeclared.md",
        "docs/conventions.md",
        "../beta/references/private.md",
        "references/../../beta/references/private.md",
        "shared/../skills/beta/references/private.md",
        "SKILL.md",
    ] {
        match composite.read_artifact(&alpha, path).await {
            Err(SkillError::Load(_)) => {}
            other => panic!("a read of {path:?} must be refused; got {other:?}"),
        }
    }
}
