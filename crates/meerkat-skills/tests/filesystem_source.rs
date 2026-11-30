//! Filesystem skill-source behavioural tests (C-T §6 #13).
//!
//! The pre-wave-a filesystem suite covered quarantine diagnostics retention,
//! collection-md fallback, and invalid-ratio health transitions. In the
//! wave-c retype the `FilesystemSkillSource` is narrower: it recursively
//! scans `<root>/<skill_dir>/SKILL.md`, constructs a typed `SkillKey` from
//! the configured `source_uuid` + directory slug, and fails `load()` for a
//! mismatched source_uuid. The old "slash path parsing" and "collection.md
//! fallback" paths are gone (source docstring at `crates/meerkat-skills/src/source/
//! filesystem.rs:3`). These tests cover the surface that actually exists in
//! wave-c — recursive scan finds nested SKILL.md files, `list()` applies
//! the `SkillFilter`, and `load()` enforces source-uuid matching.
//!
//! See `docs/wave-c-prep/test-coverage-audit.md` §6 #13 for the full
//! audit context.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use meerkat_core::skills::{
    SkillArtifact, SkillArtifactContent, SkillError, SkillFilter, SkillKey, SkillName, SkillScope,
    SkillSource, SourceUuid,
};
use meerkat_skills::FilesystemSkillSource;
use std::fs;
use std::path::Path;

fn write_skill(root: &Path, skill: &str, body: &str) {
    let dir = root.join(skill);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\n\
             name: {skill}\n\
             description: {skill} description\n\
             ---\n\
             {body}\n"
        ),
    )
    .unwrap();
}

fn write_nested_skill(root: &Path, nested: &str, skill: &str) {
    let dir = root.join(nested).join(skill);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\n\
             name: {skill}\n\
             description: nested {skill}\n\
             ---\n\
             Nested body for {skill}.\n"
        ),
    )
    .unwrap();
}

#[tokio::test]
async fn recursive_scan_finds_top_level_and_nested_skills() {
    let tmp = tempfile::tempdir().unwrap();
    let source_uuid = SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap();

    // Two top-level skill dirs + one skill nested two levels deep.
    write_skill(tmp.path(), "alpha", "alpha body");
    write_skill(tmp.path(), "beta", "beta body");
    write_nested_skill(tmp.path(), "cat-a/sub", "gamma");

    let source = FilesystemSkillSource::new_with_identity(
        tmp.path().to_path_buf(),
        SkillScope::Project,
        source_uuid.clone(),
        Default::default(),
    );

    let listed = source.list(&SkillFilter::default()).await.unwrap();

    let names: Vec<String> = listed
        .iter()
        .map(|d| d.key.skill_name.as_str().to_owned())
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()],
        "recursive scan must surface top-level and nested SKILL.md dirs; got {names:?}",
    );

    for descriptor in &listed {
        assert_eq!(
            descriptor.key.source_uuid, source_uuid,
            "every filesystem skill inherits the configured source_uuid",
        );
        assert_eq!(descriptor.scope, SkillScope::Project);
    }
}

#[tokio::test]
async fn list_applies_query_filter_case_insensitive() {
    let tmp = tempfile::tempdir().unwrap();
    let source_uuid = SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap();

    write_skill(tmp.path(), "alpha", "body");
    write_skill(tmp.path(), "beta", "body");

    let source = FilesystemSkillSource::new_with_identity(
        tmp.path().to_path_buf(),
        SkillScope::Project,
        source_uuid,
        Default::default(),
    );

    let filter = SkillFilter {
        query: Some("ALPHA".to_string()),
        source_uuid: None,
    };
    let listed = source.list(&filter).await.unwrap();
    assert_eq!(listed.len(), 1, "query filter must narrow results");
    assert_eq!(listed[0].key.skill_name.as_str(), "alpha");
}

#[tokio::test]
async fn load_rejects_mismatched_source_uuid() {
    let tmp = tempfile::tempdir().unwrap();
    let configured_uuid = SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap();
    let other_uuid = SourceUuid::parse("fe52aa61-1111-4a22-9999-bbbbbbbbbbbb").unwrap();

    write_skill(tmp.path(), "alpha", "body");

    let source = FilesystemSkillSource::new_with_identity(
        tmp.path().to_path_buf(),
        SkillScope::Project,
        configured_uuid.clone(),
        Default::default(),
    );

    // Pre-condition: the skill loads under its own source_uuid.
    let correct_key = SkillKey {
        source_uuid: configured_uuid.clone(),
        skill_name: SkillName::parse("alpha").unwrap(),
    };
    let doc = source.load(&correct_key).await.unwrap();
    assert_eq!(doc.descriptor.key, correct_key);

    // A key with a different source_uuid must NOT resolve — the filesystem
    // source owns exactly one source_uuid and rejects everything else.
    let wrong_key = SkillKey {
        source_uuid: other_uuid,
        skill_name: SkillName::parse("alpha").unwrap(),
    };
    let err = source.load(&wrong_key).await.unwrap_err();
    assert!(
        matches!(err, meerkat_core::skills::SkillError::NotFound { .. }),
        "mismatched source_uuid must surface SkillError::NotFound, got {err:?}",
    );
}

#[tokio::test]
async fn load_returns_notfound_for_missing_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let source_uuid = SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap();

    let source = FilesystemSkillSource::new_with_identity(
        tmp.path().to_path_buf(),
        SkillScope::Project,
        source_uuid.clone(),
        Default::default(),
    );

    let key = SkillKey {
        source_uuid,
        skill_name: SkillName::parse("missing").unwrap(),
    };
    let err = source.load(&key).await.unwrap_err();
    assert!(
        matches!(err, meerkat_core::skills::SkillError::NotFound { .. }),
        "load() for a directory with no SKILL.md must surface NotFound, got {err:?}",
    );
}

#[tokio::test]
async fn directories_without_skill_md_are_silently_skipped_in_list() {
    let tmp = tempfile::tempdir().unwrap();
    let source_uuid = SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap();

    write_skill(tmp.path(), "alpha", "body");
    // Sibling directory with no SKILL.md must be ignored by the recursive
    // scan — it's treated as "not a skill container", not an error.
    fs::create_dir_all(tmp.path().join("not-a-skill")).unwrap();
    fs::write(
        tmp.path().join("not-a-skill/README.md"),
        "this is not a skill directory",
    )
    .unwrap();

    let source = FilesystemSkillSource::new_with_identity(
        tmp.path().to_path_buf(),
        SkillScope::Project,
        source_uuid,
        Default::default(),
    );
    let listed = source.list(&SkillFilter::default()).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].key.skill_name.as_str(), "alpha");
}

// ---------------------------------------------------------------------------
// Skill resources: the Markdown files of a skill's own `references` directory.
// ---------------------------------------------------------------------------

/// The source id of the resource fixtures.
const RESOURCE_SOURCE: &str = "dc256086-0d2f-4f61-a307-320d4148107f";

/// Writes one file into the `references` directory of an installed skill.
fn write_reference(root: &Path, skill: &str, name: &str, content: &str) {
    let dir = root.join(skill).join("references");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), content).unwrap();
}

fn resource_key(skill: &str) -> SkillKey {
    SkillKey {
        source_uuid: SourceUuid::parse(RESOURCE_SOURCE).unwrap(),
        skill_name: SkillName::parse(skill).unwrap(),
    }
}

/// A filesystem source over `root` as a host builds it without naming any
/// skill for resources.
fn resource_source(root: &Path) -> FilesystemSkillSource {
    FilesystemSkillSource::new_with_identity(
        root.to_path_buf(),
        SkillScope::Project,
        SourceUuid::parse(RESOURCE_SOURCE).unwrap(),
        Default::default(),
    )
}

/// Default off: a source the host did not opt in answers the typed not found
/// for a skill it loads, although the skill's directory holds Markdown.
#[tokio::test]
async fn resources_default_off_source_answers_not_found_for_a_skill_with_markdown_on_disk() {
    let tmp = tempfile::tempdir().unwrap();
    write_skill(tmp.path(), "alpha", "body");
    write_reference(tmp.path(), "alpha", "guide.md", "# Guide\n");
    let source = resource_source(tmp.path());
    let key = resource_key("alpha");

    // The source loads the skill.
    assert_eq!(source.load(&key).await.unwrap().descriptor.key, key);

    match source.list_artifacts(&key).await {
        Err(SkillError::NotFound { key: missing }) => assert_eq!(missing, key),
        other => panic!("default off is the typed not found; got {other:?}"),
    }
    match source.read_artifact(&key, "references/guide.md").await {
        Err(SkillError::NotFound { key: missing }) => assert_eq!(missing, key),
        other => panic!("default off is the typed not found; got {other:?}"),
    }
}

/// A filesystem source whose host named `skills` for resources.
fn opted_in_source(root: &Path, skills: &[&str]) -> FilesystemSkillSource {
    let names = skills.iter().map(|skill| SkillName::parse(skill).unwrap());
    resource_source(root).with_skill_resources(names)
}

fn markdown(path: &str, content: &str) -> SkillArtifact {
    SkillArtifact {
        path: path.to_string(),
        mime_type: "text/markdown".to_string(),
        byte_length: content.len(),
    }
}

/// A read of `path` is refused as a path that is no resource of the skill.
async fn assert_no_resource(source: &FilesystemSkillSource, key: &SkillKey, path: &str) {
    match source.read_artifact(key, path).await {
        Err(SkillError::Load(message)) => assert_eq!(
            message.as_ref(),
            format!("skill {key} has no resource '{path}'"),
            "refusal of {path:?}"
        ),
        other => panic!("a read of {path:?} must be refused as no resource; got {other:?}"),
    }
}

/// Authorized scope: the named skill's own Markdown is listed, sorted, and
/// read.
#[tokio::test]
async fn resources_opted_in_lists_and_reads_the_authorized_skills_own_markdown() {
    let tmp = tempfile::tempdir().unwrap();
    write_skill(tmp.path(), "alpha", "body");
    write_reference(tmp.path(), "alpha", "b.md", "# B\n");
    write_reference(tmp.path(), "alpha", "a.md", "# A\n\ntext\n");
    let source = opted_in_source(tmp.path(), &["alpha"]);
    let key = resource_key("alpha");

    assert_eq!(
        source.list_artifacts(&key).await.unwrap(),
        vec![
            markdown("references/a.md", "# A\n\ntext\n"),
            markdown("references/b.md", "# B\n"),
        ]
    );
    assert_eq!(
        source.read_artifact(&key, "references/a.md").await.unwrap(),
        SkillArtifactContent {
            path: "references/a.md".to_string(),
            mime_type: "text/markdown".to_string(),
            content: "# A\n\ntext\n".to_string(),
        }
    );
    assert_eq!(
        source
            .read_artifact(&key, "references/b.md")
            .await
            .unwrap()
            .content,
        "# B\n"
    );
}

/// Authorized scope: an installed skill the host did not name answers the
/// typed not found, as in a source that serves no resources, although it
/// sits beside a named one and holds Markdown.
#[tokio::test]
async fn resources_opted_in_refuse_an_installed_skill_the_host_did_not_authorize() {
    let tmp = tempfile::tempdir().unwrap();
    write_skill(tmp.path(), "alpha", "body");
    write_reference(tmp.path(), "alpha", "guide.md", "# Guide\n");
    write_skill(tmp.path(), "beta", "body");
    write_reference(tmp.path(), "beta", "secret.md", "# Secret\n");
    let source = opted_in_source(tmp.path(), &["alpha"]);
    let unnamed = resource_key("beta");

    // The source loads the skill; the host did not name it.
    assert_eq!(source.load(&unnamed).await.unwrap().descriptor.key, unnamed);

    match source.list_artifacts(&unnamed).await {
        Err(SkillError::NotFound { key }) => assert_eq!(key, unnamed),
        other => panic!("an unnamed skill is the typed not found; got {other:?}"),
    }
    match source.read_artifact(&unnamed, "references/secret.md").await {
        Err(SkillError::NotFound { key }) => assert_eq!(key, unnamed),
        other => panic!("an unnamed skill is the typed not found; got {other:?}"),
    }
}

/// Authorized scope: a read accepts only a path equal to a listed one. No
/// spelling reaches another skill's file, the skill's own `SKILL.md`, a
/// nested file or a file by its absolute path.
#[tokio::test]
async fn resources_opted_in_refuse_paths_outside_the_enumerated_set() {
    let tmp = tempfile::tempdir().unwrap();
    write_skill(tmp.path(), "alpha", "body");
    write_reference(tmp.path(), "alpha", "guide.md", "# Guide\n");
    fs::create_dir_all(tmp.path().join("alpha/references/nested")).unwrap();
    fs::write(
        tmp.path().join("alpha/references/nested/deep.md"),
        "# Deep\n",
    )
    .unwrap();
    write_skill(tmp.path(), "beta", "body");
    write_reference(tmp.path(), "beta", "secret.md", "# Secret\n");
    let source = opted_in_source(tmp.path(), &["alpha"]);
    let key = resource_key("alpha");
    let absolute = tmp.path().join("beta/references/secret.md");

    for path in [
        "../beta/references/secret.md",
        "references/../../beta/references/secret.md",
        "references/../SKILL.md",
        "SKILL.md",
        absolute.to_str().unwrap(),
        "references/nested/deep.md",
        "references/guide.md/",
        "./references/guide.md",
        "references//guide.md",
        "/references/guide.md",
        "guide.md",
        "references",
        "",
    ] {
        assert_no_resource(&source, &key, path).await;
    }

    // The listed path itself still reads.
    assert_eq!(
        source
            .read_artifact(&key, "references/guide.md")
            .await
            .unwrap()
            .content,
        "# Guide\n"
    );
}

/// Authorized scope: an entry that is a link is not a resource of the skill,
/// wherever the link leads: to another skill's file, out of the source, or
/// to a file of the skill itself. It is neither listed nor read.
#[cfg(unix)]
#[tokio::test]
async fn resources_opted_in_do_not_serve_a_resource_that_is_a_link() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    fs::write(elsewhere.path().join("outside.md"), "# Outside\n").unwrap();
    write_skill(tmp.path(), "alpha", "body");
    write_reference(tmp.path(), "alpha", "guide.md", "# Guide\n");
    fs::create_dir_all(tmp.path().join("alpha/notes")).unwrap();
    fs::write(tmp.path().join("alpha/notes/own.md"), "# Own\n").unwrap();
    write_skill(tmp.path(), "beta", "body");
    write_reference(tmp.path(), "beta", "secret.md", "# Secret\n");
    let references = tmp.path().join("alpha/references");
    symlink(
        "../../beta/references/secret.md",
        references.join("leak.md"),
    )
    .unwrap();
    symlink(
        elsewhere.path().join("outside.md"),
        references.join("outside.md"),
    )
    .unwrap();
    symlink("../notes/own.md", references.join("inside.md")).unwrap();

    let source = opted_in_source(tmp.path(), &["alpha"]);
    let key = resource_key("alpha");

    assert_eq!(
        source.list_artifacts(&key).await.unwrap(),
        vec![markdown("references/guide.md", "# Guide\n")]
    );
    assert_no_resource(&source, &key, "references/leak.md").await;
    assert_no_resource(&source, &key, "references/outside.md").await;
    assert_no_resource(&source, &key, "references/inside.md").await;
}

/// Authorized scope: a Markdown file whose name starts with a dot is not a
/// resource of the skill. It is neither listed nor read.
#[tokio::test]
async fn resources_opted_in_do_not_serve_a_markdown_file_whose_name_starts_with_a_dot() {
    let tmp = tempfile::tempdir().unwrap();
    write_skill(tmp.path(), "alpha", "body");
    write_reference(tmp.path(), "alpha", "guide.md", "# Guide\n");
    write_reference(tmp.path(), "alpha", ".draft.md", "# Draft\n");
    write_reference(tmp.path(), "alpha", ".md", "# Bare\n");
    let source = opted_in_source(tmp.path(), &["alpha"]);
    let key = resource_key("alpha");

    assert_eq!(
        source.list_artifacts(&key).await.unwrap(),
        vec![markdown("references/guide.md", "# Guide\n")]
    );
    assert_no_resource(&source, &key, "references/.draft.md").await;
    assert_no_resource(&source, &key, "references/.md").await;
}

/// A refusal of a named skill's resources as a whole, with its exact text.
async fn assert_resources_refused(source: &FilesystemSkillSource, key: &SkillKey, refusal: &str) {
    match source.list_artifacts(key).await {
        Err(SkillError::Load(message)) => assert_eq!(message.as_ref(), refusal),
        other => panic!("the listing of {key} must be refused; got {other:?}"),
    }
    match source.read_artifact(key, "references/guide.md").await {
        Err(SkillError::Load(message)) => assert_eq!(message.as_ref(), refusal),
        other => panic!("a read of {key} must be refused; got {other:?}"),
    }
}

/// Authorized scope: a skill whose `references` directory is a link serves no
/// resources, whether the link leads to a shared directory or to a directory
/// of the skill itself. It is a refusal, not an empty listing.
#[cfg(unix)]
#[tokio::test]
async fn resources_opted_in_refuse_a_references_directory_that_is_a_link() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("shared")).unwrap();
    fs::write(tmp.path().join("shared/guide.md"), "# Shared\n").unwrap();
    write_skill(tmp.path(), "linked-out", "body");
    symlink("../shared", tmp.path().join("linked-out/references")).unwrap();
    write_skill(tmp.path(), "linked-in", "body");
    fs::create_dir_all(tmp.path().join("linked-in/docs")).unwrap();
    fs::write(tmp.path().join("linked-in/docs/guide.md"), "# Own\n").unwrap();
    symlink("docs", tmp.path().join("linked-in/references")).unwrap();

    let source = opted_in_source(tmp.path(), &["linked-out", "linked-in"]);
    for skill in ["linked-out", "linked-in"] {
        let key = resource_key(skill);
        let refusal = format!(
            "the references directory of skill {key} is a link; its resources are not served"
        );
        assert_resources_refused(&source, &key, &refusal).await;
    }
}

/// Authorized scope: a skill whose own directory is a link serves no
/// resources, although the source loads the skill through the link.
#[cfg(unix)]
#[tokio::test]
async fn resources_opted_in_refuse_a_skill_directory_that_is_a_link() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("skills");
    fs::create_dir_all(&root).unwrap();
    // Out of the source, and into a directory of the source.
    let outside = tmp.path().join("real");
    write_skill(&outside, "linked-out", "body");
    write_reference(&outside, "linked-out", "guide.md", "# Guide\n");
    symlink("../real/linked-out", root.join("linked-out")).unwrap();
    write_skill(&root.join("group"), "linked-in", "body");
    write_reference(&root.join("group"), "linked-in", "guide.md", "# Guide\n");
    symlink("group/linked-in", root.join("linked-in")).unwrap();

    let source = opted_in_source(&root, &["linked-out", "linked-in"]);
    for skill in ["linked-out", "linked-in"] {
        let key = resource_key(skill);
        // The source loads the skill through the link, as before.
        assert_eq!(source.load(&key).await.unwrap().descriptor.key, key);
        let refusal =
            format!("the directory of skill {key} is a link; its resources are not served");
        assert_resources_refused(&source, &key, &refusal).await;
    }
}

/// Authorized scope: a filesystem source that carries the builtin source id
/// serves no resources, whatever the host names.
#[tokio::test]
async fn resources_opted_in_refuse_a_source_with_the_builtin_source_id() {
    let tmp = tempfile::tempdir().unwrap();
    write_skill(tmp.path(), "alpha", "body");
    write_reference(tmp.path(), "alpha", "guide.md", "# Guide\n");
    let source = FilesystemSkillSource::new(tmp.path().to_path_buf(), SkillScope::Project)
        .with_skill_resources([SkillName::parse("alpha").unwrap()]);
    let key = SkillKey::builtin(SkillName::parse("alpha").unwrap());

    // The source loads the skill under the builtin id.
    assert_eq!(source.load(&key).await.unwrap().descriptor.key, key);

    match source.list_artifacts(&key).await {
        Err(SkillError::NotFound { key: missing }) => assert_eq!(missing, key),
        other => panic!("a source with the builtin id serves no resources; got {other:?}"),
    }
    match source.read_artifact(&key, "references/guide.md").await {
        Err(SkillError::NotFound { key: missing }) => assert_eq!(missing, key),
        other => panic!("a source with the builtin id serves no resources; got {other:?}"),
    }
}

/// Authorized scope: only Markdown directly inside the skill's own
/// `references` directory is a resource. A shared document beside the
/// skills, the skill's other files and non-Markdown files are neither
/// listed nor read.
#[tokio::test]
async fn resources_opted_in_do_not_list_shared_or_non_markdown_files() {
    let tmp = tempfile::tempdir().unwrap();
    write_skill(tmp.path(), "alpha", "body");
    write_reference(tmp.path(), "alpha", "guide.md", "# Guide\n");
    write_reference(tmp.path(), "alpha", "data.json", "{}\n");
    write_reference(tmp.path(), "alpha", "script.sh", "#!/bin/sh\n");
    write_reference(tmp.path(), "alpha", ".hidden.md", "# Hidden\n");
    write_reference(tmp.path(), "alpha", "README", "plain\n");
    write_reference(tmp.path(), "alpha", "UPPER.MD", "# Upper\n");
    fs::create_dir_all(tmp.path().join("alpha/references/dir.md")).unwrap();
    fs::create_dir_all(tmp.path().join("alpha/references/nested")).unwrap();
    fs::write(
        tmp.path().join("alpha/references/nested/deep.md"),
        "# Deep\n",
    )
    .unwrap();
    fs::write(tmp.path().join("alpha/notes.md"), "# Notes\n").unwrap();
    // Documents shared between skills: beside them, and a source-level
    // `references` directory.
    fs::create_dir_all(tmp.path().join("shared")).unwrap();
    fs::write(tmp.path().join("shared/guide.md"), "# Shared\n").unwrap();
    fs::create_dir_all(tmp.path().join("references")).unwrap();
    fs::write(tmp.path().join("references/guide.md"), "# Source level\n").unwrap();

    let source = opted_in_source(tmp.path(), &["alpha"]);
    let key = resource_key("alpha");

    assert_eq!(
        source.list_artifacts(&key).await.unwrap(),
        vec![markdown("references/guide.md", "# Guide\n")]
    );
    for path in [
        "references/data.json",
        "references/script.sh",
        "references/.hidden.md",
        "references/README",
        "references/UPPER.MD",
        "references/dir.md",
        "references/nested/deep.md",
        "notes.md",
        "../shared/guide.md",
        "../references/guide.md",
    ] {
        assert_no_resource(&source, &key, path).await;
    }
}

/// Empty versus absent: a named skill with no Markdown resource answers a
/// successful empty listing, whether it has no `references` directory, one
/// without Markdown, or a file of that name.
#[tokio::test]
async fn resources_opted_in_authorized_skill_without_markdown_is_an_empty_listing() {
    let tmp = tempfile::tempdir().unwrap();
    write_skill(tmp.path(), "bare", "body");
    write_skill(tmp.path(), "other-files", "body");
    write_reference(tmp.path(), "other-files", "data.json", "{}\n");
    write_skill(tmp.path(), "file-named-references", "body");
    fs::write(
        tmp.path().join("file-named-references/references"),
        "not a directory\n",
    )
    .unwrap();
    let source = opted_in_source(
        tmp.path(),
        &["bare", "other-files", "file-named-references"],
    );

    for skill in ["bare", "other-files", "file-named-references"] {
        let key = resource_key(skill);
        assert_eq!(
            source.list_artifacts(&key).await.unwrap(),
            Vec::new(),
            "listing of {skill}"
        );
        assert_no_resource(&source, &key, "references/guide.md").await;
    }
}

/// Empty versus absent: a key this source does not hold stays the typed not
/// found, also when the host named it, and a named skill whose `SKILL.md`
/// does not parse answers the load's own error, never a listing.
#[tokio::test]
async fn resources_opted_in_missing_or_foreign_key_is_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    write_skill(tmp.path(), "alpha", "body");
    write_reference(tmp.path(), "alpha", "guide.md", "# Guide\n");
    fs::create_dir_all(tmp.path().join("broken/references")).unwrap();
    fs::write(tmp.path().join("broken/SKILL.md"), "no frontmatter\n").unwrap();
    fs::write(tmp.path().join("broken/references/guide.md"), "# Guide\n").unwrap();
    let source = opted_in_source(tmp.path(), &["alpha", "ghost", "broken"]);

    // Named by the host, not installed.
    let ghost = resource_key("ghost");
    match source.list_artifacts(&ghost).await {
        Err(SkillError::NotFound { key }) => assert_eq!(key, ghost),
        other => panic!("a skill that is not installed is not found; got {other:?}"),
    }
    match source.read_artifact(&ghost, "references/guide.md").await {
        Err(SkillError::NotFound { key }) => assert_eq!(key, ghost),
        other => panic!("a skill that is not installed is not found; got {other:?}"),
    }

    // The named skill's name under another source's id.
    let foreign = SkillKey {
        source_uuid: SourceUuid::parse("fe52aa61-1111-4a22-9999-bbbbbbbbbbbb").unwrap(),
        skill_name: SkillName::parse("alpha").unwrap(),
    };
    match source.list_artifacts(&foreign).await {
        Err(SkillError::NotFound { key }) => assert_eq!(key, foreign),
        other => panic!("a key of another source is not found; got {other:?}"),
    }
    match source.read_artifact(&foreign, "references/guide.md").await {
        Err(SkillError::NotFound { key }) => assert_eq!(key, foreign),
        other => panic!("a key of another source is not found; got {other:?}"),
    }

    // Named by the host, installed, and not loadable.
    let broken = resource_key("broken");
    assert!(matches!(
        source.list_artifacts(&broken).await,
        Err(SkillError::Parse(_))
    ));
    assert!(matches!(
        source.read_artifact(&broken, "references/guide.md").await,
        Err(SkillError::Parse(_))
    ));
}

/// Authorized scope: the stated limits. A resource over the byte limit is
/// listed with its length and its read is refused; one at the limit reads;
/// a resource that is not UTF-8 is refused; a skill with more resources than
/// the count limit answers an error, not a cut listing.
#[tokio::test]
async fn resources_opted_in_refuse_a_resource_over_the_size_limit() {
    use meerkat_skills::source::filesystem::{MAX_SKILL_RESOURCE_BYTES, MAX_SKILL_RESOURCES};

    let limit = usize::try_from(MAX_SKILL_RESOURCE_BYTES).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    write_skill(tmp.path(), "alpha", "body");
    let at_limit = "a".repeat(limit);
    let over_limit = "b".repeat(limit + 1);
    write_reference(tmp.path(), "alpha", "at-limit.md", &at_limit);
    write_reference(tmp.path(), "alpha", "over-limit.md", &over_limit);
    fs::write(
        tmp.path().join("alpha/references/binary.md"),
        [0xff_u8, 0xfe, 0x00],
    )
    .unwrap();
    write_skill(tmp.path(), "many", "body");
    for index in 0..=MAX_SKILL_RESOURCES {
        write_reference(tmp.path(), "many", &format!("r{index:03}.md"), "x\n");
    }
    let source = opted_in_source(tmp.path(), &["alpha", "many"]);
    let key = resource_key("alpha");

    let listed = source.list_artifacts(&key).await.unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|artifact| (artifact.path.as_str(), artifact.byte_length))
            .collect::<Vec<_>>(),
        vec![
            ("references/at-limit.md", limit),
            ("references/binary.md", 3),
            ("references/over-limit.md", limit + 1),
        ]
    );
    assert_eq!(
        source
            .read_artifact(&key, "references/at-limit.md")
            .await
            .unwrap()
            .content,
        at_limit
    );
    match source.read_artifact(&key, "references/over-limit.md").await {
        Err(SkillError::Load(message)) => assert_eq!(
            message.as_ref(),
            format!(
                "resource 'references/over-limit.md' of skill {key} is longer than the limit \
                 of {MAX_SKILL_RESOURCE_BYTES} bytes"
            )
        ),
        other => panic!("a resource over the limit is refused; got {other:?}"),
    }
    match source.read_artifact(&key, "references/binary.md").await {
        Err(SkillError::Load(message)) => assert_eq!(
            message.as_ref(),
            format!("resource 'references/binary.md' of skill {key} is not valid UTF-8")
        ),
        other => panic!("a resource that is not UTF-8 is refused; got {other:?}"),
    }

    let many = resource_key("many");
    let too_many = format!(
        "skill {many} has {} resources, more than the limit of {MAX_SKILL_RESOURCES}",
        MAX_SKILL_RESOURCES + 1
    );
    match source.list_artifacts(&many).await {
        Err(SkillError::Load(message)) => assert_eq!(message.as_ref(), too_many),
        other => panic!("more resources than the limit is an error; got {other:?}"),
    }
    match source.read_artifact(&many, "references/r000.md").await {
        Err(SkillError::Load(message)) => assert_eq!(message.as_ref(), too_many),
        other => panic!("more resources than the limit is an error; got {other:?}"),
    }
}
