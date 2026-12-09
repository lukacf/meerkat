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
use meerkat_skills::{
    FilesystemSkillSource, SharedSkillDocument, SharedSkillDocumentError,
    SharedSkillDocumentRefusal,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
// ---------------------------------------------------------------------------
// A shared document of a plugin: one Markdown file of the directory tree the
// skills live in, which the host lets the skills it names read under their
// own keys.
// ---------------------------------------------------------------------------

/// The shared document of the plugin fixtures.
const COMMON: &str = "# Common\n\nread by two skills\n";

/// A plugin directory: its skills in `<plugin>/skills/<skill>/`, its other
/// files anywhere else under the plugin root.
struct Plugin {
    tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Plugin {
    fn new(skills: &[&str]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("plugin");
        for skill in skills {
            write_skill(&root.join("skills"), skill, "body");
        }
        Self { tmp, root }
    }

    /// The directory the plugin's skill source is built over.
    fn skills(&self) -> PathBuf {
        self.root.join("skills")
    }

    /// A path beside the plugin root, in the directory that holds it.
    fn beside(&self, name: &str) -> PathBuf {
        self.tmp.path().canonicalize().unwrap().join(name)
    }

    /// Writes one file of the plugin, by its path inside the plugin root.
    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// The plugin's skill source as a host builds it without a declaration.
    fn source(&self) -> FilesystemSkillSource {
        resource_source(&self.skills())
    }

    /// The host's declaration of `document` of this plugin for `skills`.
    fn shared(&self, document: &str, skills: &[&str]) -> SharedSkillDocument {
        SharedSkillDocument::new(&self.root, document, names(skills)).unwrap()
    }

    /// The plugin's skill source with `document` declared for `skills`.
    fn sharing(&self, document: &str, skills: &[&str]) -> FilesystemSkillSource {
        self.source()
            .with_shared_document(self.shared(document, skills))
            .unwrap()
    }
}

fn names(skills: &[&str]) -> Vec<SkillName> {
    skills
        .iter()
        .map(|skill| SkillName::parse(skill).unwrap())
        .collect()
}

/// A read of the shared document listed as `path` is refused for `cause`.
async fn assert_not_served(
    source: &FilesystemSkillSource,
    key: &SkillKey,
    path: &str,
    cause: &str,
) {
    match source.read_artifact(key, path).await {
        Err(SkillError::Load(message)) => assert_eq!(
            message.as_ref(),
            format!("shared document '{path}' of skill {key} is not served: {cause}")
        ),
        other => panic!("a read of {path:?} must be refused for {cause:?}; got {other:?}"),
    }
}

/// The listing of `key` and a read of `path` are the typed not found, as in
/// a source that serves no resources.
async fn assert_not_found(source: &FilesystemSkillSource, key: &SkillKey, path: &str) {
    match source.list_artifacts(key).await {
        Err(SkillError::NotFound { key: missing }) => assert_eq!(&missing, key),
        other => panic!("the listing of {key} must be the typed not found; got {other:?}"),
    }
    match source.read_artifact(key, path).await {
        Err(SkillError::NotFound { key: missing }) => assert_eq!(&missing, key),
        other => panic!("a read of {key} must be the typed not found; got {other:?}"),
    }
}

/// The rule that refused a declaration.
fn refusal_of<T>(result: Result<T, SharedSkillDocumentError>) -> SharedSkillDocumentRefusal {
    match result {
        Err(error) => error.kind(),
        Ok(_) => panic!("the declaration must be refused; it was taken"),
    }
}

/// The declaration is exact: an absolute plugin root, and one relative path
/// of plain names to a Markdown file. Nothing else is a declaration, so no
/// declared path can leave the root by its spelling.
#[test]
fn shared_document_declaration_takes_one_markdown_path_inside_an_absolute_root() {
    for document in ["common.md", "docs/common.md", "docs/guides/common.md"] {
        let declared =
            SharedSkillDocument::new("/opt/plugins/team", document, names(&["alpha"])).unwrap();
        assert_eq!(declared.resource_path(), format!("shared/{document}"));
    }

    for document in [
        "",
        "/opt/plugins/team/common.md",
        "../common.md",
        "docs/../common.md",
        "docs/../../common.md",
        "./common.md",
        "docs/./common.md",
        "docs//common.md",
        "docs/common.md/",
        "docs/",
        "docs",
        "common.txt",
        "common",
        ".md",
        "docs/.common.md",
        "common.MD",
        "docs\0/common.md",
        "docs\\common.md",
        "docs/..\\common.md",
    ] {
        match SharedSkillDocument::new("/opt/plugins/team", document, names(&["alpha"])) {
            Err(error) => assert_eq!(
                error.kind(),
                SharedSkillDocumentRefusal::DocumentPath,
                "refusal of {document:?}"
            ),
            Ok(taken) => panic!("{document:?} is no document path; got {taken:?}"),
        }
    }

    match SharedSkillDocument::new("plugins/team", "common.md", names(&["alpha"])) {
        Err(error) => assert_eq!(
            error.kind(),
            SharedSkillDocumentRefusal::PluginRootNotAbsolute
        ),
        Ok(taken) => panic!("a relative plugin root is no declaration; got {taken:?}"),
    }
}

/// A refused declaration says which rule refused it, and its text names
/// what was declared. It converts into the load error with that text, so a
/// caller that returns `SkillError` can use `?` on a declaration.
#[test]
fn shared_document_refusal_names_its_rule_and_converts_into_the_load_error_with_its_text() {
    use meerkat_skills::source::filesystem::MAX_SKILL_RESOURCES;

    fn through_the_question_mark(
        declared: Result<SharedSkillDocument, SharedSkillDocumentError>,
    ) -> Result<SharedSkillDocument, SkillError> {
        Ok(declared?)
    }

    let plugin = Plugin::new(&["alpha"]);
    let skills = plugin.skills();
    let relative_root =
        SharedSkillDocument::new("plugins/team", "common.md", names(&["alpha"])).unwrap_err();
    let no_document_path =
        SharedSkillDocument::new(&plugin.root, "../common.md", names(&["alpha"])).unwrap_err();
    let name_for_two_files = plugin
        .sharing("common.md", &["alpha"])
        .with_shared_document(
            SharedSkillDocument::new(&skills, "common.md", names(&["alpha"])).unwrap(),
        )
        .err()
        .unwrap();
    let mut source = plugin.source();
    for index in 0..MAX_SKILL_RESOURCES {
        source
            .declare_shared_document(plugin.shared(&format!("d{index:03}.md"), &["alpha"]))
            .unwrap();
    }
    let too_many = source
        .declare_shared_document(plugin.shared("one-too-many.md", &["alpha"]))
        .unwrap_err();

    for (error, kind, text) in [
        (
            relative_root,
            SharedSkillDocumentRefusal::PluginRootNotAbsolute,
            "plugin root 'plugins/team' of a shared document is refused: it must be an absolute \
             path"
                .to_string(),
        ),
        (
            no_document_path,
            SharedSkillDocumentRefusal::DocumentPath,
            "shared document path '../common.md' is refused: it must be a relative path whose \
             parts are plain names (no empty part, no '.', no '..', no backslash) and whose \
             last part ends in '.md' and does not start with a dot"
                .to_string(),
        ),
        (
            name_for_two_files,
            SharedSkillDocumentRefusal::NameForTwoFiles,
            format!(
                "shared document 'shared/common.md' is refused: skill 'alpha' already reads a \
                 document of that name under the plugin root '{}', and one name cannot stand \
                 for a second file under '{}'",
                plugin.root.display(),
                skills.display()
            ),
        ),
        (
            too_many,
            SharedSkillDocumentRefusal::TooManyDocuments,
            format!(
                "shared document 'shared/one-too-many.md' is refused: skill 'alpha' already has \
                 {MAX_SKILL_RESOURCES} shared documents, the most one skill is served"
            ),
        ),
    ] {
        assert_eq!(error.kind(), kind, "{text}");
        assert_eq!(error.to_string(), text);
        match SkillError::from(error) {
            SkillError::Load(message) => assert_eq!(message.as_ref(), text),
            other => panic!("a refused declaration converts into a load error; got {other:?}"),
        }
    }

    match through_the_question_mark(SharedSkillDocument::new(
        "plugins/team",
        "common.md",
        names(&["alpha"]),
    )) {
        Err(SkillError::Load(message)) => assert_eq!(
            message.as_ref(),
            "plugin root 'plugins/team' of a shared document is refused: it must be an absolute \
             path"
        ),
        other => panic!("a refused declaration converts into a load error; got {other:?}"),
    }
}

/// The grant: each skill the declaration names lists the shared document
/// under its own key, by a name outside its own resources, and reads its
/// bytes. Nothing else of the skill is served by this declaration.
#[tokio::test]
async fn shared_document_is_listed_and_read_under_each_named_skills_own_key() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    plugin.write("docs/common.md", COMMON);
    // Own Markdown the host did not name the skill for.
    write_reference(&plugin.skills(), "alpha", "guide.md", "# Guide\n");
    let source = plugin.sharing("docs/common.md", &["alpha", "beta"]);

    for skill in ["alpha", "beta"] {
        let key = resource_key(skill);
        assert_eq!(
            source.list_artifacts(&key).await.unwrap(),
            vec![markdown("shared/docs/common.md", COMMON)],
            "listing of {skill}"
        );
        assert_eq!(
            source
                .read_artifact(&key, "shared/docs/common.md")
                .await
                .unwrap(),
            SkillArtifactContent {
                path: "shared/docs/common.md".to_string(),
                mime_type: "text/markdown".to_string(),
                content: COMMON.to_string(),
            },
            "read of {skill}"
        );
    }
    assert_no_resource(&source, &resource_key("alpha"), "references/guide.md").await;
}

/// The layout with the document directly beside the skill directories: the
/// plugin root is the directory the source is built over. The document is
/// served by its listed name; its parent-relative spelling stays refused.
#[tokio::test]
async fn shared_document_beside_the_skill_directories_is_served_by_its_listed_name_only() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    write_skill(&root, "alpha", "body");
    write_skill(&root, "beta", "body");
    fs::write(root.join("common.md"), COMMON).unwrap();
    let declaration =
        SharedSkillDocument::new(&root, "common.md", names(&["alpha", "beta"])).unwrap();
    let source = resource_source(&root)
        .with_shared_document(declaration)
        .unwrap();

    for skill in ["alpha", "beta"] {
        let key = resource_key(skill);
        assert_eq!(
            source.list_artifacts(&key).await.unwrap(),
            vec![markdown("shared/common.md", COMMON)],
            "listing of {skill}"
        );
        assert_eq!(
            source
                .read_artifact(&key, "shared/common.md")
                .await
                .unwrap()
                .content,
            COMMON,
            "read of {skill}"
        );
        assert_no_resource(&source, &key, "../common.md").await;
        assert_no_resource(&source, &key, "common.md").await;
    }
}

/// The shared document joins the own resources of a skill the host also
/// named for those. A skill's own resources are listed under `references/`
/// and a shared document under `shared/`, so two files of one name stay two
/// entries, each read with its own bytes.
#[tokio::test]
async fn shared_document_joins_a_skills_own_resources_under_a_name_that_cannot_collide() {
    let plugin = Plugin::new(&["alpha"]);
    write_reference(&plugin.skills(), "alpha", "common.md", "# Own\n");
    plugin.write("references/common.md", COMMON);
    plugin.write("common.md", "# Root\n");
    let source = plugin
        .source()
        .with_skill_resources(names(&["alpha"]))
        .with_shared_document(plugin.shared("references/common.md", &["alpha"]))
        .unwrap()
        .with_shared_document(plugin.shared("common.md", &["alpha"]))
        .unwrap();
    let key = resource_key("alpha");

    assert_eq!(
        source.list_artifacts(&key).await.unwrap(),
        vec![
            markdown("references/common.md", "# Own\n"),
            markdown("shared/common.md", "# Root\n"),
            markdown("shared/references/common.md", COMMON),
        ]
    );
    for (path, content) in [
        ("references/common.md", "# Own\n"),
        ("shared/common.md", "# Root\n"),
        ("shared/references/common.md", COMMON),
    ] {
        assert_eq!(
            source.read_artifact(&key, path).await.unwrap(),
            SkillArtifactContent {
                path: path.to_string(),
                mime_type: "text/markdown".to_string(),
                content: content.to_string(),
            }
        );
    }
}

/// Exact grant: a skill of the same plugin that the declaration does not
/// name neither lists nor reads the shared document. One named by nothing
/// answers the typed not found, as in a source that serves no resources;
/// one named for its own resources keeps exactly those.
#[tokio::test]
async fn shared_document_is_not_served_to_a_skill_the_declaration_does_not_name() {
    let plugin = Plugin::new(&["alpha", "beta", "gamma", "delta"]);
    plugin.write("docs/common.md", COMMON);
    write_reference(&plugin.skills(), "delta", "guide.md", "# Guide\n");
    let source = plugin
        .source()
        .with_skill_resources(names(&["delta"]))
        .with_shared_document(plugin.shared("docs/common.md", &["alpha", "beta"]))
        .unwrap();

    // Installed in the same plugin, named by no declaration.
    let unnamed = resource_key("gamma");
    assert_eq!(source.load(&unnamed).await.unwrap().descriptor.key, unnamed);
    assert_not_found(&source, &unnamed, "shared/docs/common.md").await;

    // Named for its own resources only.
    let own_only = resource_key("delta");
    assert_eq!(
        source.list_artifacts(&own_only).await.unwrap(),
        vec![markdown("references/guide.md", "# Guide\n")]
    );
    assert_no_resource(&source, &own_only, "shared/docs/common.md").await;

    // The named skills beside them are served.
    assert_eq!(
        source.list_artifacts(&resource_key("beta")).await.unwrap(),
        vec![markdown("shared/docs/common.md", COMMON)]
    );
}

/// Several declarations on one source add up. The same plugin root and
/// document declared again add their skills to those named before, so a
/// host may declare skill by skill; a skill no declaration names stays
/// unserved.
#[tokio::test]
async fn shared_document_declared_again_adds_its_skills_to_those_named_before() {
    let plugin = Plugin::new(&["alpha", "beta", "gamma"]);
    plugin.write("docs/common.md", COMMON);
    let source = plugin
        .source()
        .with_shared_document(plugin.shared("docs/common.md", &["alpha"]))
        .unwrap()
        .with_shared_document(plugin.shared("docs/common.md", &["beta"]))
        .unwrap()
        .with_shared_document(plugin.shared("docs/common.md", &["alpha"]))
        .unwrap();

    for skill in ["alpha", "beta"] {
        let key = resource_key(skill);
        assert_eq!(
            source.list_artifacts(&key).await.unwrap(),
            vec![markdown("shared/docs/common.md", COMMON)],
            "listing of {skill}"
        );
        assert_eq!(
            source
                .read_artifact(&key, "shared/docs/common.md")
                .await
                .unwrap()
                .content,
            COMMON,
            "read of {skill}"
        );
    }
    assert_not_found(&source, &resource_key("gamma"), "shared/docs/common.md").await;
}

/// One listed name of one skill cannot stand for two files. Two plugin
/// roots, one inside the other, may each hold a document of one path: named
/// for different skills both are served, each skill reading the file of its
/// own declaration; a declaration that would give one skill the name a
/// second time is refused where it is made, and settles nothing silently.
#[tokio::test]
async fn shared_document_name_cannot_stand_for_two_files_of_one_skill() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    plugin.write("common.md", "# Of the plugin\n");
    plugin.write("skills/common.md", "# Of the skills directory\n");
    let outer = || plugin.shared("common.md", &["alpha"]);
    let inner = |skills: &[&str]| {
        SharedSkillDocument::new(plugin.skills(), "common.md", names(skills)).unwrap()
    };
    let listed = "shared/common.md";

    // Named for different skills: two files under one name, one for each.
    let source = plugin
        .source()
        .with_shared_document(outer())
        .unwrap()
        .with_shared_document(inner(&["beta"]))
        .unwrap();
    for (skill, content) in [
        ("alpha", "# Of the plugin\n"),
        ("beta", "# Of the skills directory\n"),
    ] {
        let key = resource_key(skill);
        assert_eq!(
            source.list_artifacts(&key).await.unwrap(),
            vec![markdown(listed, content)],
            "listing of {skill}"
        );
        assert_eq!(
            source.read_artifact(&key, listed).await.unwrap().content,
            content,
            "read of {skill}"
        );
    }

    // The name a second time for one skill: refused, in either order.
    assert_eq!(
        refusal_of(
            plugin
                .source()
                .with_shared_document(outer())
                .unwrap()
                .with_shared_document(inner(&["alpha", "beta"]))
        ),
        SharedSkillDocumentRefusal::NameForTwoFiles
    );
    assert_eq!(
        refusal_of(
            plugin
                .source()
                .with_shared_document(inner(&["alpha", "beta"]))
                .unwrap()
                .with_shared_document(outer())
        ),
        SharedSkillDocumentRefusal::NameForTwoFiles
    );

    // A root is compared as it is written when declarations are put
    // together. The same directory by another spelling is another root
    // there: for another skill it is served, the same file; for a skill
    // that already has the name it is refused, although the file is one.
    let respelled = plugin.skills().join("..");
    let again =
        |skills: &[&str]| SharedSkillDocument::new(&respelled, "common.md", names(skills)).unwrap();
    let source = plugin
        .source()
        .with_shared_document(outer())
        .unwrap()
        .with_shared_document(again(&["beta"]))
        .unwrap();
    assert_eq!(
        source
            .read_artifact(&resource_key("beta"), listed)
            .await
            .unwrap()
            .content,
        "# Of the plugin\n"
    );
    assert_eq!(
        refusal_of(
            plugin
                .source()
                .with_shared_document(outer())
                .unwrap()
                .with_shared_document(again(&["alpha"]))
        ),
        SharedSkillDocumentRefusal::NameForTwoFiles
    );
}

/// A declaration made through the form that keeps the source is judged as
/// the builder's is, and a refused one changes nothing: the documents
/// declared before it, the own resources the host named a skill for and the
/// skills themselves are served as before, and a skill only a refused
/// declaration named gains nothing.
#[tokio::test]
async fn shared_document_refused_by_the_declaration_that_keeps_the_source_changes_nothing() {
    use meerkat_skills::source::filesystem::MAX_SKILL_RESOURCES;

    let plugin = Plugin::new(&["alpha", "beta", "gamma"]);
    plugin.write("docs/common.md", COMMON);
    plugin.write("skills/docs/common.md", "# Of the skills directory\n");
    write_reference(&plugin.skills(), "alpha", "guide.md", "# Guide\n");
    for index in 1..MAX_SKILL_RESOURCES {
        plugin.write(&format!("more/d{index:03}.md"), "y\n");
    }
    plugin.write("more/one-too-many.md", "z\n");
    let mut source = plugin.source().with_skill_resources(names(&["alpha"]));
    let alpha = resource_key("alpha");
    let beta = resource_key("beta");
    let common = "shared/docs/common.md";

    // Taken: served to both named skills.
    source
        .declare_shared_document(plugin.shared("docs/common.md", &["alpha", "beta"]))
        .unwrap();
    for key in [&alpha, &beta] {
        assert_eq!(
            source.read_artifact(key, common).await.unwrap().content,
            COMMON
        );
    }

    // Refused: the name a second time for one skill, under another root.
    let second_file = SharedSkillDocument::new(
        plugin.skills(),
        "docs/common.md",
        names(&["alpha", "gamma"]),
    )
    .unwrap();
    assert_eq!(
        refusal_of(source.declare_shared_document(second_file)),
        SharedSkillDocumentRefusal::NameForTwoFiles
    );

    // Refused: one shared document more than one skill is served.
    for index in 1..MAX_SKILL_RESOURCES {
        source
            .declare_shared_document(plugin.shared(&format!("more/d{index:03}.md"), &["alpha"]))
            .unwrap();
    }
    assert_eq!(
        refusal_of(
            source.declare_shared_document(
                plugin.shared("more/one-too-many.md", &["alpha", "gamma"])
            )
        ),
        SharedSkillDocumentRefusal::TooManyDocuments
    );

    // The source is what it was before the two refusals.
    let listed = source.list_artifacts(&alpha).await.unwrap();
    assert_eq!(listed.len(), 1 + MAX_SKILL_RESOURCES);
    assert_eq!(listed[0], markdown("references/guide.md", "# Guide\n"));
    assert_eq!(listed[1], markdown(common, COMMON));
    assert_eq!(
        source.list_artifacts(&beta).await.unwrap(),
        vec![markdown(common, COMMON)]
    );
    for key in [&alpha, &beta] {
        assert_eq!(
            source.read_artifact(key, common).await.unwrap().content,
            COMMON
        );
    }
    assert_eq!(
        source
            .read_artifact(&alpha, "references/guide.md")
            .await
            .unwrap()
            .content,
        "# Guide\n"
    );
    assert_no_resource(&source, &alpha, "shared/more/one-too-many.md").await;
    // The skill only the two refused declarations named.
    assert_not_found(&source, &resource_key("gamma"), common).await;
}

/// Exact grant: no skill of another plugin reads the document. A source of
/// another plugin without the declaration answers the typed not found. One
/// handed the declaration is served nothing, because its skills do not lie
/// inside the declared plugin root: also when its path begins with the
/// text of that root, and when its skills directory is a link that sits
/// inside the root and leads out of it. A key of another source id is not
/// found.
#[tokio::test]
async fn shared_document_is_not_served_to_a_skill_of_another_plugin() {
    let plugin = Plugin::new(&["alpha"]);
    plugin.write("docs/common.md", COMMON);
    let other = Plugin::new(&["alpha"]);
    let key = resource_key("alpha");
    let listed = "shared/docs/common.md";
    let outside = "the skill's directory is not inside the plugin root";

    // The plugin's own source serves it.
    let own = plugin.sharing("docs/common.md", &["alpha"]);
    assert_eq!(
        own.list_artifacts(&key).await.unwrap(),
        vec![markdown(listed, COMMON)]
    );

    // The other plugin's source, as its host built it.
    assert_not_found(&other.source(), &key, listed).await;

    // The other plugin's source, handed this plugin's declaration.
    let crossed = other
        .source()
        .with_shared_document(plugin.shared("docs/common.md", &["alpha"]))
        .unwrap();
    assert_eq!(crossed.list_artifacts(&key).await.unwrap(), Vec::new());
    assert_not_served(&crossed, &key, listed, outside).await;

    // A directory beside the plugin whose path begins with the root's text.
    let beside = plugin.beside("plugin-other");
    write_skill(&beside.join("skills"), "alpha", "body");
    let prefixed = resource_source(&beside.join("skills"))
        .with_shared_document(plugin.shared("docs/common.md", &["alpha"]))
        .unwrap();
    assert_eq!(prefixed.list_artifacts(&key).await.unwrap(), Vec::new());
    assert_not_served(&prefixed, &key, listed, outside).await;

    // A skills directory inside the plugin root that is a link out of it.
    #[cfg(unix)]
    {
        let linked = Plugin::new(&[]);
        linked.write("docs/common.md", COMMON);
        std::os::unix::fs::symlink(other.skills(), linked.skills()).unwrap();
        let source = linked.sharing("docs/common.md", &["alpha"]);
        assert_eq!(source.load(&key).await.unwrap().descriptor.key, key);
        assert_eq!(source.list_artifacts(&key).await.unwrap(), Vec::new());
        assert_not_served(&source, &key, listed, outside).await;
    }

    // The named skill's name under another source's id.
    let foreign = SkillKey {
        source_uuid: SourceUuid::parse("fe52aa61-1111-4a22-9999-bbbbbbbbbbbb").unwrap(),
        skill_name: SkillName::parse("alpha").unwrap(),
    };
    assert_not_found(&own, &foreign, listed).await;
}

/// Each named skill is judged by where its own directory lies, not by the
/// source it is a skill of: the source's directory may lie above the plugin
/// root. Here the declared root is one skill's own directory. That skill
/// reads the document; the skill beside it, named in the same declaration,
/// lies outside the root and is served nothing.
#[tokio::test]
async fn shared_document_binds_each_named_skill_by_where_its_own_directory_lies() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    plugin.write("skills/alpha/notes/common.md", COMMON);
    let root = plugin.skills().join("alpha");
    let declaration =
        SharedSkillDocument::new(&root, "notes/common.md", names(&["alpha", "beta"])).unwrap();
    let source = plugin.source().with_shared_document(declaration).unwrap();
    let listed = "shared/notes/common.md";

    let inside = resource_key("alpha");
    assert_eq!(
        source.list_artifacts(&inside).await.unwrap(),
        vec![markdown(listed, COMMON)]
    );
    assert_eq!(
        source.read_artifact(&inside, listed).await.unwrap().content,
        COMMON
    );

    let outside = resource_key("beta");
    assert_eq!(source.list_artifacts(&outside).await.unwrap(), Vec::new());
    assert_not_served(
        &source,
        &outside,
        listed,
        "the skill's directory is not inside the plugin root",
    )
    .await;
}

/// The plugin root is opened by the path the host declared, as a source's
/// directory is: a link in that path is followed. Whether a skill lies
/// inside it is read from the directories themselves, so it does not matter
/// by which path either was named: the root through a link and the source
/// by its own path, or the other way round.
#[cfg(unix)]
#[tokio::test]
async fn shared_document_plugin_root_is_opened_as_declared_and_judged_by_what_it_is() {
    let plugin = Plugin::new(&["alpha"]);
    plugin.write("docs/common.md", COMMON);
    let alias = plugin.beside("alias");
    std::os::unix::fs::symlink(&plugin.root, &alias).unwrap();
    let key = resource_key("alpha");
    let listed = "shared/docs/common.md";
    let through_the_link =
        || SharedSkillDocument::new(&alias, "docs/common.md", names(&["alpha"])).unwrap();

    for source in [
        // The root through the link, the source by its own path.
        plugin
            .source()
            .with_shared_document(through_the_link())
            .unwrap(),
        // The source through the link, the root by its own path.
        resource_source(&alias.join("skills"))
            .with_shared_document(plugin.shared("docs/common.md", &["alpha"]))
            .unwrap(),
        // Both through the link.
        resource_source(&alias.join("skills"))
            .with_shared_document(through_the_link())
            .unwrap(),
        // The root spelled with a trailing separator.
        plugin
            .source()
            .with_shared_document(
                SharedSkillDocument::new(
                    format!("{}/", plugin.root.display()),
                    "docs/common.md",
                    names(&["alpha"]),
                )
                .unwrap(),
            )
            .unwrap(),
        // The root spelled through a directory of its own and back.
        plugin
            .source()
            .with_shared_document(
                SharedSkillDocument::new(
                    plugin.root.join("docs").join(".."),
                    "docs/common.md",
                    names(&["alpha"]),
                )
                .unwrap(),
            )
            .unwrap(),
    ] {
        assert_eq!(
            source.list_artifacts(&key).await.unwrap(),
            vec![markdown(listed, COMMON)]
        );
        assert_eq!(
            source.read_artifact(&key, listed).await.unwrap().content,
            COMMON
        );
    }

    // A plugin root that does not open: left out, and the cause on a read.
    let missing = plugin.beside("nowhere");
    let source = plugin
        .source()
        .with_shared_document(
            SharedSkillDocument::new(&missing, "docs/common.md", names(&["alpha"])).unwrap(),
        )
        .unwrap();
    assert_eq!(source.list_artifacts(&key).await.unwrap(), Vec::new());
    match source.read_artifact(&key, listed).await {
        Err(SkillError::Load(message)) => assert!(
            message.starts_with(&format!(
                "shared document '{listed}' of skill {key} is not served: the plugin root \
                 cannot be opened: "
            )),
            "{message}"
        ),
        other => panic!("a plugin root that does not open is refused; got {other:?}"),
    }
}

/// Exact grant: a read accepts only the listed name of the declared
/// document, compared as it is written. No spelling reaches another file of
/// the plugin, the document by another name, or a file of another skill.
#[tokio::test]
async fn shared_document_read_accepts_only_the_listed_name() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    plugin.write("docs/common.md", COMMON);
    plugin.write("docs/other.md", "# Other\n");
    plugin.write("notes.md", "# Notes\n");
    write_reference(&plugin.skills(), "beta", "secret.md", "# Secret\n");
    let source = plugin.sharing("docs/common.md", &["alpha"]);
    let key = resource_key("alpha");
    let absolute = plugin.root.join("docs/common.md");

    for path in [
        // Other files of the plugin.
        "shared/docs/other.md",
        "shared/notes.md",
        "docs/other.md",
        "../../docs/other.md",
        "shared/docs/../notes.md",
        // The document by any name but the listed one.
        "docs/common.md",
        "../docs/common.md",
        "../../docs/common.md",
        "shared/docs/../docs/common.md",
        "shared/docs/common.md/",
        "./shared/docs/common.md",
        "shared//docs/common.md",
        "/shared/docs/common.md",
        "shared/docs/Common.md",
        "SHARED/docs/common.md",
        "shared/docs/common.md ",
        "shared/docs",
        "shared",
        "",
        absolute.to_str().unwrap(),
        // Files of another skill and of the skill itself.
        "../beta/references/secret.md",
        "shared/skills/beta/references/secret.md",
        "shared/skills/beta/SKILL.md",
        "shared/skills/alpha/SKILL.md",
        "SKILL.md",
    ] {
        assert_no_resource(&source, &key, path).await;
    }

    // The listed name itself still reads.
    assert_eq!(
        source
            .read_artifact(&key, "shared/docs/common.md")
            .await
            .unwrap()
            .content,
        COMMON
    );
}

/// No link is followed below the plugin root. A declared document that is a
/// link, or that lies behind a directory that is a link, is neither listed
/// nor read, whether the link leads out of the plugin root or to a file of
/// the plugin; the document beside it is served.
#[cfg(unix)]
#[tokio::test]
async fn shared_document_behind_a_link_is_not_served_wherever_the_link_leads() {
    use std::os::unix::fs::symlink;

    let plugin = Plugin::new(&["alpha"]);
    let elsewhere = tempfile::tempdir().unwrap();
    fs::write(elsewhere.path().join("outside.md"), "# Outside\n").unwrap();
    fs::create_dir_all(elsewhere.path().join("docs")).unwrap();
    fs::write(elsewhere.path().join("docs/common.md"), "# Outside\n").unwrap();
    plugin.write("docs/common.md", COMMON);
    plugin.write("docs/real.md", "# Real\n");
    // Documents that are links: out of the plugin, and to a file of it.
    symlink(
        elsewhere.path().join("outside.md"),
        plugin.root.join("docs/out.md"),
    )
    .unwrap();
    symlink("real.md", plugin.root.join("docs/in.md")).unwrap();
    // Directories that are links: out of the plugin, and to one of it.
    symlink(elsewhere.path().join("docs"), plugin.root.join("away")).unwrap();
    symlink("docs", plugin.root.join("alias")).unwrap();

    let mut source = plugin.source();
    for document in [
        "docs/common.md",
        "docs/out.md",
        "docs/in.md",
        "away/common.md",
        "alias/common.md",
    ] {
        source = source
            .with_shared_document(plugin.shared(document, &["alpha"]))
            .unwrap();
    }
    let key = resource_key("alpha");

    assert_eq!(
        source.list_artifacts(&key).await.unwrap(),
        vec![markdown("shared/docs/common.md", COMMON)]
    );
    assert_not_served(&source, &key, "shared/docs/out.md", "it is a link").await;
    assert_not_served(&source, &key, "shared/docs/in.md", "it is a link").await;
    assert_not_served(
        &source,
        &key,
        "shared/away/common.md",
        "'away' on its path is a link",
    )
    .await;
    assert_not_served(
        &source,
        &key,
        "shared/alias/common.md",
        "'alias' on its path is a link",
    )
    .await;
    assert_eq!(
        source
            .read_artifact(&key, "shared/docs/common.md")
            .await
            .unwrap()
            .content,
        COMMON
    );
}

/// The declaration names a path, not a content. A second name of a file
/// elsewhere (a hard link) cannot be told from a file of the plugin, so it
/// is served: whoever can write under the plugin root decides what is read.
#[cfg(unix)]
#[tokio::test]
async fn shared_document_that_is_a_second_name_of_a_file_elsewhere_is_served_as_a_file() {
    let plugin = Plugin::new(&["alpha"]);
    let elsewhere = plugin.beside("elsewhere.md");
    fs::write(&elsewhere, "# Elsewhere\n").unwrap();
    fs::create_dir_all(plugin.root.join("docs")).unwrap();
    fs::hard_link(&elsewhere, plugin.root.join("docs/common.md")).unwrap();
    let source = plugin.sharing("docs/common.md", &["alpha"]);
    let key = resource_key("alpha");

    assert_eq!(
        source.list_artifacts(&key).await.unwrap(),
        vec![markdown("shared/docs/common.md", "# Elsewhere\n")]
    );
    assert_eq!(
        source
            .read_artifact(&key, "shared/docs/common.md")
            .await
            .unwrap()
            .content,
        "# Elsewhere\n"
    );
}

/// A declared document that is removed, or replaced by something that is no
/// regular file, is left out of the listing and its read answers an error
/// that names the cause. Nothing else changes: the skill's own resources,
/// its other shared document and the other named skill answer as before,
/// and the document is served again once it is back.
#[tokio::test]
async fn shared_document_removed_or_replaced_answers_an_error_and_breaks_nothing_else() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    plugin.write("docs/common.md", COMMON);
    plugin.write("notes/second.md", "# Second\n");
    write_reference(&plugin.skills(), "alpha", "guide.md", "# Guide\n");
    let source = plugin
        .source()
        .with_skill_resources(names(&["alpha"]))
        .with_shared_document(plugin.shared("docs/common.md", &["alpha", "beta"]))
        .unwrap()
        .with_shared_document(plugin.shared("notes/second.md", &["alpha"]))
        .unwrap();
    let alpha = resource_key("alpha");
    let beta = resource_key("beta");
    let common = "shared/docs/common.md";
    let document = plugin.root.join("docs/common.md");
    let guide = markdown("references/guide.md", "# Guide\n");
    let second = markdown("shared/notes/second.md", "# Second\n");

    assert_eq!(
        source.list_artifacts(&alpha).await.unwrap(),
        vec![guide.clone(), markdown(common, COMMON), second.clone()]
    );
    assert_eq!(
        source.list_artifacts(&beta).await.unwrap(),
        vec![markdown(common, COMMON)]
    );

    // What is left for each skill while the document is not served.
    let assert_the_rest_is_served = async || {
        assert_eq!(
            source.list_artifacts(&alpha).await.unwrap(),
            vec![guide.clone(), second.clone()]
        );
        assert_eq!(source.list_artifacts(&beta).await.unwrap(), Vec::new());
        assert_eq!(
            source
                .read_artifact(&alpha, "references/guide.md")
                .await
                .unwrap()
                .content,
            "# Guide\n"
        );
        assert_eq!(
            source
                .read_artifact(&alpha, "shared/notes/second.md")
                .await
                .unwrap()
                .content,
            "# Second\n"
        );
    };

    // Removed.
    fs::remove_file(&document).unwrap();
    for key in [&alpha, &beta] {
        assert_not_served(&source, key, common, "it does not exist").await;
    }
    assert_the_rest_is_served().await;

    // Replaced by a directory.
    fs::create_dir(&document).unwrap();
    for key in [&alpha, &beta] {
        assert_not_served(&source, key, common, "it is not a regular file").await;
    }
    assert_the_rest_is_served().await;
    fs::remove_dir(&document).unwrap();

    // Replaced by a named pipe: the open does not wait for a writer.
    #[cfg(target_os = "linux")]
    {
        rustix::fs::mknodat(
            rustix::fs::CWD,
            document.as_path(),
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        for key in [&alpha, &beta] {
            assert_not_served(&source, key, common, "it is not a regular file").await;
        }
        assert_the_rest_is_served().await;
        fs::remove_file(&document).unwrap();
    }

    // Its directory removed, then replaced by a file.
    fs::remove_dir(plugin.root.join("docs")).unwrap();
    for key in [&alpha, &beta] {
        assert_not_served(&source, key, common, "'docs' on its path does not exist").await;
    }
    fs::write(plugin.root.join("docs"), "a file\n").unwrap();
    for key in [&alpha, &beta] {
        assert_not_served(
            &source,
            key,
            common,
            "'docs' on its path is not a directory",
        )
        .await;
    }
    assert_the_rest_is_served().await;
    fs::remove_file(plugin.root.join("docs")).unwrap();

    // Back, with other bytes: served again, read from the file as it is now.
    plugin.write("docs/common.md", "# Common, again\n");
    for key in [&alpha, &beta] {
        assert_eq!(
            source.read_artifact(key, common).await.unwrap().content,
            "# Common, again\n"
        );
    }
    assert_eq!(
        source.list_artifacts(&beta).await.unwrap(),
        vec![markdown(common, "# Common, again\n")]
    );
}

/// The bounds of a read of a skill's own resource hold for a shared
/// document: one over the byte limit is listed with its length and its read
/// is refused, one at the limit reads, one that is not UTF-8 is refused,
/// and the bytes of one that reads are returned as they are.
#[tokio::test]
async fn shared_document_keeps_the_read_bounds_of_a_skills_own_resources() {
    use meerkat_skills::source::filesystem::MAX_SKILL_RESOURCE_BYTES;

    let limit = usize::try_from(MAX_SKILL_RESOURCE_BYTES).unwrap();
    let plugin = Plugin::new(&["alpha"]);
    let at_limit = "a".repeat(limit);
    let over_limit = "b".repeat(limit + 1);
    let exact = "\u{feff}# Title\r\n\r\ntext\twith a tab\0and a NUL\r\n";
    plugin.write("docs/at-limit.md", &at_limit);
    plugin.write("docs/over-limit.md", &over_limit);
    plugin.write("docs/binary.md", [0xff_u8, 0xfe, 0x00]);
    plugin.write("docs/exact.md", exact);
    let mut source = plugin.source();
    for document in [
        "docs/at-limit.md",
        "docs/over-limit.md",
        "docs/binary.md",
        "docs/exact.md",
    ] {
        source = source
            .with_shared_document(plugin.shared(document, &["alpha"]))
            .unwrap();
    }
    let key = resource_key("alpha");

    let listed = source.list_artifacts(&key).await.unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|artifact| (artifact.path.as_str(), artifact.byte_length))
            .collect::<Vec<_>>(),
        vec![
            ("shared/docs/at-limit.md", limit),
            ("shared/docs/binary.md", 3),
            ("shared/docs/exact.md", exact.len()),
            ("shared/docs/over-limit.md", limit + 1),
        ]
    );
    assert_eq!(
        source
            .read_artifact(&key, "shared/docs/at-limit.md")
            .await
            .unwrap()
            .content,
        at_limit
    );
    assert_eq!(
        source
            .read_artifact(&key, "shared/docs/exact.md")
            .await
            .unwrap()
            .content,
        exact
    );
    match source
        .read_artifact(&key, "shared/docs/over-limit.md")
        .await
    {
        Err(SkillError::Load(message)) => assert_eq!(
            message.as_ref(),
            format!(
                "resource 'shared/docs/over-limit.md' of skill {key} is longer than the limit \
                 of {MAX_SKILL_RESOURCE_BYTES} bytes"
            )
        ),
        other => panic!("a shared document over the limit is refused; got {other:?}"),
    }
    match source.read_artifact(&key, "shared/docs/binary.md").await {
        Err(SkillError::Load(message)) => assert_eq!(
            message.as_ref(),
            format!("resource 'shared/docs/binary.md' of skill {key} is not valid UTF-8")
        ),
        other => panic!("a shared document that is not UTF-8 is refused; got {other:?}"),
    }
}

/// Shared documents have a count bound of their own, held where they are
/// declared, so a declaration takes nothing from a skill's own resources: a
/// skill at the limit of its own resources keeps every one of them beside
/// its shared document. The declaration that would give one skill more
/// shared documents than the limit is refused; one that adds nothing new
/// for that skill, or names another skill, is taken.
#[tokio::test]
async fn shared_documents_are_bounded_where_declared_and_take_nothing_from_own_resources() {
    use meerkat_skills::source::filesystem::MAX_SKILL_RESOURCES;

    let plugin = Plugin::new(&["alpha", "beta", "many"]);
    plugin.write("docs/common.md", COMMON);
    for index in 0..MAX_SKILL_RESOURCES {
        write_reference(&plugin.skills(), "many", &format!("r{index:03}.md"), "x\n");
        plugin.write(&format!("docs/d{index:03}.md"), "y\n");
    }
    plugin.write("docs/one-more.md", "z\n");

    // A skill with as many resources of its own as the limit allows.
    let source = plugin
        .source()
        .with_skill_resources(names(&["many"]))
        .with_shared_document(plugin.shared("docs/common.md", &["many"]))
        .unwrap();
    let many = resource_key("many");
    let listed = source.list_artifacts(&many).await.unwrap();
    assert_eq!(listed.len(), MAX_SKILL_RESOURCES + 1);
    assert_eq!(listed[0], markdown("references/r000.md", "x\n"));
    assert_eq!(
        listed[MAX_SKILL_RESOURCES],
        markdown("shared/docs/common.md", COMMON)
    );
    for (path, content) in [
        ("references/r000.md", "x\n"),
        ("references/r063.md", "x\n"),
        ("shared/docs/common.md", COMMON),
    ] {
        assert_eq!(
            source.read_artifact(&many, path).await.unwrap().content,
            content
        );
    }

    // As many shared documents for one skill as the limit allows.
    let mut source = plugin.source();
    for index in 0..MAX_SKILL_RESOURCES {
        source = source
            .with_shared_document(plugin.shared(&format!("docs/d{index:03}.md"), &["alpha"]))
            .unwrap();
    }
    // Nothing new for that skill, and another skill: both taken.
    let source = source
        .with_shared_document(plugin.shared("docs/d000.md", &["alpha"]))
        .unwrap()
        .with_shared_document(plugin.shared("docs/one-more.md", &["beta"]))
        .unwrap();
    let alpha = resource_key("alpha");
    assert_eq!(
        source.list_artifacts(&alpha).await.unwrap().len(),
        MAX_SKILL_RESOURCES
    );
    assert_eq!(
        source.list_artifacts(&resource_key("beta")).await.unwrap(),
        vec![markdown("shared/docs/one-more.md", "z\n")]
    );
    // One more for that skill: refused.
    assert_eq!(
        refusal_of(
            source.with_shared_document(plugin.shared("docs/one-more.md", &["alpha", "beta"]))
        ),
        SharedSkillDocumentRefusal::TooManyDocuments
    );
}

/// A source that judges links by the paths its host does not trust asks
/// them of a shared document too. A document a confined process could
/// change is neither listed nor read, and where such a process could change
/// files anywhere under the plugin root, no document of that root is.
#[tokio::test]
async fn shared_document_at_a_path_the_host_does_not_trust_is_not_served() {
    let plugin = Plugin::new(&["alpha"]);
    plugin.write("docs/common.md", COMMON);
    plugin.write("drop/common.md", "# Dropped\n");
    let key = resource_key("alpha");
    let declared = |untrusted: meerkat_skills::UntrustedPaths| {
        plugin
            .source()
            .with_untrusted_targets(untrusted)
            .with_shared_document(plugin.shared("docs/common.md", &["alpha"]))
            .unwrap()
            .with_shared_document(plugin.shared("drop/common.md", &["alpha"]))
            .unwrap()
    };

    // One document at a path the host does not trust.
    let writable = plugin.root.join("drop");
    let source = declared(Arc::new(move |path: &Path, _subtree: bool| {
        path.starts_with(&writable)
    }));
    assert_eq!(
        source.list_artifacts(&key).await.unwrap(),
        vec![markdown("shared/docs/common.md", COMMON)]
    );
    assert_not_served(
        &source,
        &key,
        "shared/drop/common.md",
        "a confined process can change it",
    )
    .await;

    // The plugin root, with what is under it, not trusted.
    let root = plugin.root.clone();
    let source = declared(Arc::new(move |path: &Path, subtree: bool| {
        subtree && path == root
    }));
    assert_eq!(source.list_artifacts(&key).await.unwrap(), Vec::new());
    for listed in ["shared/docs/common.md", "shared/drop/common.md"] {
        assert_not_served(
            &source,
            &key,
            listed,
            "a confined process can change files under the plugin root",
        )
        .await;
    }
}

/// A shared document is served only for a skill this source loads from a
/// directory of its own: a named skill that is not installed is not found,
/// one whose `SKILL.md` does not parse answers the load's own error, and
/// one the source loads through a link is refused.
#[cfg(unix)]
#[tokio::test]
async fn shared_document_is_served_only_for_a_skill_the_source_loads_from_its_own_directory() {
    use std::os::unix::fs::symlink;

    let plugin = Plugin::new(&["alpha"]);
    plugin.write("docs/common.md", COMMON);
    fs::create_dir_all(plugin.skills().join("broken")).unwrap();
    fs::write(plugin.skills().join("broken/SKILL.md"), "no frontmatter\n").unwrap();
    write_skill(&plugin.root.join("elsewhere"), "linked", "body");
    symlink("../elsewhere/linked", plugin.skills().join("linked")).unwrap();
    let source = plugin.sharing("docs/common.md", &["alpha", "ghost", "broken", "linked"]);
    let listed = "shared/docs/common.md";

    // Named by the host, not installed.
    assert_not_found(&source, &resource_key("ghost"), listed).await;

    // Named by the host, installed, and not loadable.
    let broken = resource_key("broken");
    assert!(matches!(
        source.list_artifacts(&broken).await,
        Err(SkillError::Parse(_))
    ));
    assert!(matches!(
        source.read_artifact(&broken, listed).await,
        Err(SkillError::Parse(_))
    ));

    // Named by the host and loaded through a link.
    let linked = resource_key("linked");
    assert_eq!(source.load(&linked).await.unwrap().descriptor.key, linked);
    let refusal =
        format!("the directory of skill {linked} is a link; its resources are not served");
    match source.list_artifacts(&linked).await {
        Err(SkillError::Load(message)) => assert_eq!(message.as_ref(), refusal),
        other => panic!("the listing of {linked} must be refused; got {other:?}"),
    }
    match source.read_artifact(&linked, listed).await {
        Err(SkillError::Load(message)) => assert_eq!(message.as_ref(), refusal),
        other => panic!("a read of {linked} must be refused; got {other:?}"),
    }

    // The named skill in its own directory is served.
    assert_eq!(
        source
            .read_artifact(&resource_key("alpha"), listed)
            .await
            .unwrap()
            .content,
        COMMON
    );
}

/// Default off: a document beside the skills changes no answer of a source
/// whose host declared none. A source that names nothing answers the typed
/// not found; one that names a skill for its own resources serves exactly
/// those, and refuses the document by every spelling.
#[tokio::test]
async fn shared_document_on_disk_without_a_declaration_changes_no_answer() {
    let plugin = Plugin::new(&["alpha", "beta"]);
    plugin.write("docs/common.md", COMMON);
    plugin.write("skills/common.md", COMMON);
    write_reference(&plugin.skills(), "alpha", "guide.md", "# Guide\n");
    let alpha = resource_key("alpha");
    let beta = resource_key("beta");

    let source = plugin.source();
    for key in [&alpha, &beta] {
        assert_not_found(&source, key, "shared/docs/common.md").await;
    }

    let source = plugin.source().with_skill_resources(names(&["alpha"]));
    assert_eq!(
        source.list_artifacts(&alpha).await.unwrap(),
        vec![markdown("references/guide.md", "# Guide\n")]
    );
    for path in [
        "shared/docs/common.md",
        "shared/common.md",
        "../../docs/common.md",
        "../common.md",
        "docs/common.md",
        "common.md",
    ] {
        assert_no_resource(&source, &alpha, path).await;
    }
    assert_not_found(&source, &beta, "shared/docs/common.md").await;
}

#[cfg(unix)]
mod shared_document_refusal_controls {
    use super::{markdown, names, resource_key, resource_source, write_skill};
    use meerkat_core::skills::{SkillArtifactContent, SkillError, SkillKey, SkillSource};
    use meerkat_skills::{FilesystemSkillSource, SharedSkillDocument, SharedSkillDocumentRefusal};
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    const CONTENT: &str = "# Shared control\nApproved for named skills.\n";
    const LISTED: &str = "shared/docs/common.md";

    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let fixture_root = temp.path().canonicalize().unwrap().join("plugin");
            for name in ["alpha", "beta", "unnamed"] {
                write_skill(&fixture_root.join("skills"), name, "fixture skill");
            }
            fs::create_dir_all(fixture_root.join("docs")).unwrap();
            fs::write(fixture_root.join("docs/common.md"), CONTENT).unwrap();
            Self {
                _temp: temp,
                root: fixture_root,
            }
        }

        fn source(&self) -> FilesystemSkillSource {
            resource_source(&self.root.join("skills"))
        }

        fn declaration(&self, document: &str, skills: &[&str]) -> SharedSkillDocument {
            declaration(&self.root, document, skills)
        }
    }

    fn declaration(root: &Path, document: &str, skills: &[&str]) -> SharedSkillDocument {
        SharedSkillDocument::new(root, document, names(skills)).unwrap()
    }

    // Keep the host's addition at one call site: declaration validation and
    // adding a declaration are separate public operations.
    fn add(source: FilesystemSkillSource, document: SharedSkillDocument) -> FilesystemSkillSource {
        source
            .with_shared_document(document)
            .expect("nonconflicting declaration must be accepted")
    }

    async fn assert_loaded(source: &FilesystemSkillSource, skill: &str) -> SkillKey {
        let key = resource_key(skill);
        assert_eq!(
            source
                .load(&key)
                .await
                .expect("fixture skill must load")
                .descriptor
                .key,
            key,
            "fixture must reach resource authorization for a real skill"
        );
        key
    }

    async fn assert_read(
        source: &FilesystemSkillSource,
        key: &SkillKey,
        path: &str,
        content: &str,
    ) {
        assert_eq!(
            source
                .read_artifact(key, path)
                .await
                .expect("approved resource must read"),
            SkillArtifactContent {
                path: path.to_owned(),
                mime_type: "text/markdown".to_owned(),
                content: content.to_owned(),
            }
        );
    }

    async fn assert_load_refusal(source: &FilesystemSkillSource, key: &SkillKey, path: &str) {
        let result = source.read_artifact(key, path).await;
        assert!(
            matches!(result, Err(SkillError::Load(_))),
            "resource refusal for {path:?} must be Load, got {result:?}"
        );
    }

    async fn assert_not_found(source: &FilesystemSkillSource, key: &SkillKey, path: &str) {
        for result in [
            source.list_artifacts(key).await.map(|_| ()),
            source.read_artifact(key, path).await.map(|_| ()),
        ] {
            match result {
                Err(SkillError::NotFound { key: refused }) => assert_eq!(refused, *key),
                other => panic!("unnamed key must remain NotFound, got {other:?}"),
            }
        }
    }

    // A refused document must disappear from discovery as well as fail a
    // read. A directory can fail an OS read even without the regular-file
    // guard, so asserting the listing is essential to that control.
    async fn assert_omitted_and_refused(
        source: &FilesystemSkillSource,
        key: &SkillKey,
        path: &str,
    ) {
        let listed = source
            .list_artifacts(key)
            .await
            .expect("named skill must list");
        assert!(
            listed.iter().all(|artifact| artifact.path != path),
            "refused resource {path:?} was listed: {listed:?}"
        );
        assert_load_refusal(source, key, path).await;
    }

    #[tokio::test]
    async fn two_named_skills_list_and_read_exactly_the_approved_document() {
        let fixture = Fixture::new();
        let source = add(
            fixture.source(),
            fixture.declaration("docs/common.md", &["alpha", "beta"]),
        );
        for skill in ["alpha", "beta"] {
            let key = assert_loaded(&source, skill).await;
            assert_eq!(
                source.list_artifacts(&key).await.unwrap(),
                vec![markdown(LISTED, CONTENT)]
            );
            assert_read(&source, &key, LISTED, CONTENT).await;
        }
    }

    #[tokio::test]
    async fn an_unnamed_skill_of_the_same_plugin_gets_no_grant() {
        let fixture = Fixture::new();
        let source = add(
            fixture.source(),
            fixture.declaration("docs/common.md", &["alpha", "beta"]),
        );
        let alpha = assert_loaded(&source, "alpha").await;
        assert_read(&source, &alpha, LISTED, CONTENT).await;
        let unnamed = assert_loaded(&source, "unnamed").await;
        assert_not_found(&source, &unnamed, LISTED).await;
    }

    #[tokio::test]
    async fn the_same_named_skill_of_another_plugin_gets_no_grant() {
        let approved = Fixture::new();
        let other = Fixture::new();
        // Both sources deliberately use the same source UUID. A foreign UUID
        // refusal must not mask a missing plugin-membership check.
        let source = add(
            other.source(),
            approved.declaration("docs/common.md", &["alpha"]),
        );
        let key = assert_loaded(&source, "alpha").await;
        assert_omitted_and_refused(&source, &key, LISTED).await;
        let approved_source = add(
            approved.source(),
            approved.declaration("docs/common.md", &["alpha"]),
        );
        assert_read(&approved_source, &key, LISTED, CONTENT).await;
    }

    #[tokio::test]
    async fn another_real_path_under_the_root_is_not_a_resource() {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("docs/other.md"), "not approved").unwrap();
        let source = add(
            fixture.source(),
            fixture.declaration("docs/common.md", &["alpha"]),
        );
        let key = assert_loaded(&source, "alpha").await;
        assert_read(&source, &key, LISTED, CONTENT).await;
        assert_eq!(
            source.list_artifacts(&key).await.unwrap(),
            vec![markdown(LISTED, CONTENT)]
        );
        assert_load_refusal(&source, &key, "shared/docs/other.md").await;
    }

    #[test]
    fn dot_dot_declarations_are_refused_before_any_file_lookup() {
        let fixture = Fixture::new();
        // These paths can normalize to a real file. Refusal is about the
        // declaration's spelling, not a missing file in the fixture.
        fs::write(fixture.root.join("common.md"), CONTENT).unwrap();
        for document in [
            "docs/../common.md",
            "../plugin/docs/common.md",
            "docs/../../plugin/docs/common.md",
        ] {
            let result = SharedSkillDocument::new(&fixture.root, document, names(&["alpha"]));
            let error = result.expect_err("dot-dot declaration must be refused");
            assert_eq!(
                error.kind(),
                SharedSkillDocumentRefusal::DocumentPath,
                "declaration {document:?} must have the path refusal"
            );
        }
    }

    #[tokio::test]
    async fn alternate_read_spellings_cannot_select_the_declared_document() {
        let fixture = Fixture::new();
        let source = add(
            fixture.source(),
            fixture.declaration("docs/common.md", &["alpha"]),
        );
        let key = assert_loaded(&source, "alpha").await;
        assert_read(&source, &key, LISTED, CONTENT).await;
        for path in [
            "shared/docs/../docs/common.md",
            "shared/./docs/common.md",
            "shared/docs//common.md",
            "../../docs/common.md",
            "docs/common.md",
        ] {
            assert_load_refusal(&source, &key, path).await;
        }
        assert_load_refusal(
            &source,
            &key,
            fixture.root.join("docs/common.md").to_str().unwrap(),
        )
        .await;
    }

    async fn linked_document_is_refused(outside: bool) {
        let fixture = Fixture::new();
        let elsewhere = tempfile::tempdir().unwrap();
        let target = if outside {
            elsewhere.path().join("target.md")
        } else {
            fixture.root.join("docs/target.md")
        };
        fs::write(&target, "linked content which must not be served").unwrap();
        symlink(&target, fixture.root.join("docs/link.md")).unwrap();
        let source = add(
            add(
                fixture.source(),
                fixture.declaration("docs/common.md", &["alpha"]),
            ),
            fixture.declaration("docs/link.md", &["alpha"]),
        );
        let key = assert_loaded(&source, "alpha").await;
        assert_read(&source, &key, LISTED, CONTENT).await;
        assert_omitted_and_refused(&source, &key, "shared/docs/link.md").await;
    }

    #[tokio::test]
    async fn a_document_symlink_outside_the_root_is_not_followed() {
        linked_document_is_refused(true).await;
    }

    #[tokio::test]
    async fn a_document_symlink_inside_the_root_is_not_followed() {
        linked_document_is_refused(false).await;
    }

    async fn linked_parent_is_refused(outside: bool) {
        let fixture = Fixture::new();
        let elsewhere = tempfile::tempdir().unwrap();
        let target = if outside {
            elsewhere.path().join("real")
        } else {
            fixture.root.join("real")
        };
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("common.md"), "behind a linked directory").unwrap();
        symlink(&target, fixture.root.join("linked")).unwrap();
        let source = add(
            add(
                fixture.source(),
                fixture.declaration("docs/common.md", &["alpha"]),
            ),
            fixture.declaration("linked/common.md", &["alpha"]),
        );
        let key = assert_loaded(&source, "alpha").await;
        assert_read(&source, &key, LISTED, CONTENT).await;
        assert_omitted_and_refused(&source, &key, "shared/linked/common.md").await;
    }

    #[tokio::test]
    async fn an_intermediate_symlink_outside_the_root_is_not_followed() {
        linked_parent_is_refused(true).await;
    }

    #[tokio::test]
    async fn an_intermediate_symlink_inside_the_root_is_not_followed() {
        linked_parent_is_refused(false).await;
    }

    #[tokio::test]
    async fn a_directory_in_the_document_place_is_not_listed_or_read() {
        let fixture = Fixture::new();
        fs::create_dir(fixture.root.join("docs/directory.md")).unwrap();
        let source = add(
            add(
                fixture.source(),
                fixture.declaration("docs/common.md", &["alpha"]),
            ),
            fixture.declaration("docs/directory.md", &["alpha"]),
        );
        let key = assert_loaded(&source, "alpha").await;
        assert_read(&source, &key, LISTED, CONTENT).await;
        assert_omitted_and_refused(&source, &key, "shared/docs/directory.md").await;
    }

    #[tokio::test]
    async fn source_root_above_the_plugin_is_valid_for_a_skill_in_the_plugin() {
        let temp = tempfile::tempdir().unwrap();
        let source_root = temp.path().canonicalize().unwrap();
        write_skill(&source_root, "alpha", "fixture skill");
        let plugin = source_root.join("alpha");
        fs::write(plugin.join("common.md"), CONTENT).unwrap();
        // load() addresses a direct child skill. The plugin root is that
        // child's directory, so the source is above the plugin while the
        // actual loaded skill remains within it.
        let source = add(
            resource_source(&source_root),
            declaration(&plugin, "common.md", &["alpha"]),
        );
        let key = assert_loaded(&source, "alpha").await;
        assert_eq!(
            source.list_artifacts(&key).await.unwrap(),
            vec![markdown("shared/common.md", CONTENT)]
        );
        assert_read(&source, &key, "shared/common.md", CONTENT).await;
    }

    #[tokio::test]
    async fn source_root_equal_to_the_plugin_is_valid() {
        let fixture = Fixture::new();
        write_skill(&fixture.root, "direct", "fixture skill");
        let source = add(
            resource_source(&fixture.root),
            fixture.declaration("docs/common.md", &["direct"]),
        );
        let key = assert_loaded(&source, "direct").await;
        assert_read(&source, &key, LISTED, CONTENT).await;
    }

    #[tokio::test]
    async fn a_named_skill_outside_the_plugin_is_refused_even_when_source_is_above_both() {
        let temp = tempfile::tempdir().unwrap();
        let source_root = temp.path().canonicalize().unwrap();
        write_skill(&source_root, "alpha", "approved skill");
        write_skill(&source_root, "beta", "outside skill");
        let plugin = source_root.join("alpha");
        fs::write(plugin.join("common.md"), CONTENT).unwrap();
        let source = add(
            resource_source(&source_root),
            declaration(&plugin, "common.md", &["alpha", "beta"]),
        );
        let alpha = assert_loaded(&source, "alpha").await;
        let beta = assert_loaded(&source, "beta").await;
        assert_read(&source, &alpha, "shared/common.md", CONTENT).await;
        assert_omitted_and_refused(&source, &beta, "shared/common.md").await;
    }

    #[tokio::test]
    async fn nested_plugin_roots_do_not_grant_an_outer_skill_an_inner_document() {
        let fixture = Fixture::new();
        let inner = fixture.root.join("skills/alpha");
        fs::write(inner.join("inner.md"), "inner only").unwrap();
        let source = add(
            add(
                fixture.source(),
                fixture.declaration("docs/common.md", &["alpha", "beta"]),
            ),
            declaration(&inner, "inner.md", &["alpha", "beta"]),
        );
        let alpha = assert_loaded(&source, "alpha").await;
        let beta = assert_loaded(&source, "beta").await;
        assert_read(&source, &alpha, LISTED, CONTENT).await;
        assert_read(&source, &beta, LISTED, CONTENT).await;
        assert_read(&source, &alpha, "shared/inner.md", "inner only").await;
        assert_omitted_and_refused(&source, &beta, "shared/inner.md").await;
    }

    #[tokio::test]
    async fn repeated_same_file_declarations_join_the_named_skills() {
        let fixture = Fixture::new();
        for order in [["alpha", "beta"], ["beta", "alpha"]] {
            let source = add(
                add(
                    add(
                        fixture.source(),
                        fixture.declaration("docs/common.md", &[order[0]]),
                    ),
                    fixture.declaration("docs/common.md", &[order[1]]),
                ),
                fixture.declaration("docs/common.md", &[order[0]]),
            );
            for skill in ["alpha", "beta"] {
                let key = assert_loaded(&source, skill).await;
                assert_eq!(
                    source.list_artifacts(&key).await.unwrap(),
                    vec![markdown(LISTED, CONTENT)],
                    "duplicate declaration must neither replace a grant nor duplicate a listing"
                );
                assert_read(&source, &key, LISTED, CONTENT).await;
            }
        }
    }

    #[tokio::test]
    async fn a_hard_linked_skill_file_does_not_make_an_outside_directory_a_plugin_member() {
        use std::os::unix::fs::MetadataExt;
        let approved = Fixture::new();
        let other = Fixture::new();
        let inside_dir = approved.root.join("skills/alpha");
        let outside_dir = other.root.join("skills/alpha");
        let inside_file = inside_dir.join("SKILL.md");
        let outside_file = outside_dir.join("SKILL.md");
        fs::remove_file(&outside_file).unwrap();
        fs::hard_link(&inside_file, &outside_file).unwrap();
        let identity = |path: &Path| {
            let metadata = fs::metadata(path).unwrap();
            (metadata.dev(), metadata.ino())
        };
        assert_eq!(
            identity(&inside_file),
            identity(&outside_file),
            "fixture must share the SKILL file"
        );
        assert_ne!(
            identity(&inside_dir),
            identity(&outside_dir),
            "fixture must retain different skill directories"
        );
        let source = add(
            other.source(),
            approved.declaration("docs/common.md", &["alpha"]),
        );
        let key = assert_loaded(&source, "alpha").await;
        assert_omitted_and_refused(&source, &key, LISTED).await;
    }

    async fn differently_spelled_roots_use_directory_identity(first: &str, second: &str) {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let declared_root = base.join(first);
        let source_plugin = base.join(second);
        write_skill(&declared_root.join("skills"), "alpha", "fixture skill");
        write_skill(&source_plugin.join("skills"), "alpha", "fixture skill");
        fs::write(declared_root.join("common.md"), CONTENT).unwrap();
        let identity = |path: &Path| {
            let metadata = fs::metadata(path).unwrap();
            (metadata.dev(), metadata.ino())
        };
        let same_directory = identity(&declared_root) == identity(&source_plugin);
        let source = add(
            resource_source(&source_plugin.join("skills")),
            declaration(&declared_root, "common.md", &["alpha"]),
        );
        let key = assert_loaded(&source, "alpha").await;
        if same_directory {
            // A folding filesystem can give both spellings the same actual
            // directory. This is the approved root, not a foreign plugin.
            assert_read(&source, &key, "shared/common.md", CONTENT).await;
        } else {
            assert_omitted_and_refused(&source, &key, "shared/common.md").await;
        }
    }

    #[tokio::test]
    async fn roots_differing_only_in_case_use_actual_directory_identity() {
        differently_spelled_roots_use_directory_identity("plugin", "PLUGIN").await;
    }

    #[tokio::test]
    async fn roots_differing_only_in_unicode_normalization_use_actual_directory_identity() {
        differently_spelled_roots_use_directory_identity("caf\u{e9}", "cafe\u{301}").await;
    }

    #[tokio::test]
    async fn different_files_with_the_same_listing_are_allowed_for_disjoint_skills() {
        let fixture = Fixture::new();
        let inner = fixture.root.join("skills");
        fs::write(fixture.root.join("common.md"), "outer alpha").unwrap();
        fs::write(inner.join("common.md"), "inner beta").unwrap();
        let source = add(
            add(
                fixture.source(),
                fixture.declaration("common.md", &["alpha"]),
            ),
            declaration(&inner, "common.md", &["beta"]),
        );
        for (skill, content) in [("alpha", "outer alpha"), ("beta", "inner beta")] {
            let key = assert_loaded(&source, skill).await;
            assert_eq!(
                source.list_artifacts(&key).await.unwrap(),
                vec![markdown("shared/common.md", content)]
            );
            assert_read(&source, &key, "shared/common.md", content).await;
        }
    }

    async fn assert_skill_path_refused(source: &FilesystemSkillSource, key: &SkillKey) {
        match source.list_artifacts(key).await {
            Ok(listed) => assert!(
                listed.iter().all(|artifact| artifact.path != LISTED),
                "linked skill must not gain shared discovery: {listed:?}"
            ),
            Err(SkillError::Load(_)) => {}
            other => panic!(
                "a loaded skill with a forbidden path must be omitted or Load-refused: {other:?}"
            ),
        }
        assert_load_refusal(source, key, LISTED).await;
    }

    #[tokio::test]
    async fn a_linked_skill_directory_below_the_plugin_root_is_refused() {
        for outside in [false, true] {
            let fixture = Fixture::new();
            let elsewhere = tempfile::tempdir().unwrap();
            let original = fixture.root.join("skills/alpha");
            let moved = if outside {
                elsewhere.path().join("real-alpha")
            } else {
                fixture.root.join("real-alpha")
            };
            fs::rename(&original, &moved).unwrap();
            symlink(&moved, &original).unwrap();
            let source = add(
                fixture.source(),
                fixture.declaration("docs/common.md", &["alpha", "beta"]),
            );
            let beta = assert_loaded(&source, "beta").await;
            assert_read(&source, &beta, LISTED, CONTENT).await;
            // Ordinary skill loading permits this link; shared-resource
            // authorization independently refuses the linked directory.
            let alpha = assert_loaded(&source, "alpha").await;
            assert_skill_path_refused(&source, &alpha).await;
        }
    }

    #[tokio::test]
    async fn a_linked_skill_file_keeps_existing_load_and_untrusted_path_rules() {
        for outside in [false, true] {
            let fixture = Fixture::new();
            let elsewhere = tempfile::tempdir().unwrap();
            let original = fixture.root.join("skills/alpha/SKILL.md");
            let moved = if outside {
                elsewhere
                    .path()
                    .canonicalize()
                    .unwrap()
                    .join("alpha-skill.md")
            } else {
                fixture.root.join("docs/alpha-skill.md")
            };
            fs::rename(&original, &moved).unwrap();
            symlink(&moved, &original).unwrap();
            let source = add(
                fixture.source(),
                fixture.declaration("docs/common.md", &["alpha", "beta"]),
            );
            let beta = assert_loaded(&source, "beta").await;
            assert_read(&source, &beta, LISTED, CONTENT).await;
            // The shared grant binds the skill's real directory. Its
            // SKILL.md leaf keeps the source's existing loading policy.
            let alpha = assert_loaded(&source, "alpha").await;
            assert_eq!(
                source.list_artifacts(&alpha).await.unwrap(),
                vec![markdown(LISTED, CONTENT)]
            );
            assert_read(&source, &alpha, LISTED, CONTENT).await;

            if outside {
                let untrusted_target = moved.clone();
                let guarded = add(
                    fixture.source().with_untrusted_targets(std::sync::Arc::new(
                        move |path: &Path, _subtree: bool| path == untrusted_target,
                    )),
                    fixture.declaration("docs/common.md", &["alpha", "beta"]),
                );
                match guarded.load(&alpha).await {
                    Err(SkillError::NotFound { key }) => assert_eq!(key, alpha),
                    other => panic!("untrusted linked SKILL target must not load: {other:?}"),
                }
                assert_not_found(&guarded, &alpha, LISTED).await;
                let beta = assert_loaded(&guarded, "beta").await;
                assert_read(&guarded, &beta, LISTED, CONTENT).await;
            }
        }
    }

    #[tokio::test]
    async fn case_and_unicode_variants_do_not_alias_the_exact_listed_resource_key() {
        let fixture = Fixture::new();
        for document in ["docs/COMMON.md", "docs/caf\u{e9}.md", "docs/cafe\u{301}.md"] {
            fs::write(fixture.root.join(document), CONTENT).unwrap();
        }
        let source = add(
            add(
                fixture.source(),
                fixture.declaration("docs/common.md", &["alpha"]),
            ),
            fixture.declaration("docs/caf\u{e9}.md", &["alpha"]),
        );
        let key = assert_loaded(&source, "alpha").await;
        assert_read(&source, &key, LISTED, CONTENT).await;
        assert_read(&source, &key, "shared/docs/caf\u{e9}.md", CONTENT).await;
        // Both wrong spellings resolve to real fixture files, whether or
        // not this filesystem folds them onto the approved file. The
        // public resource name still must equal the declared listing key.
        assert_load_refusal(&source, &key, "shared/docs/COMMON.md").await;
        assert_load_refusal(&source, &key, "shared/docs/cafe\u{301}.md").await;
    }

    #[tokio::test]
    async fn a_second_declaration_with_a_conflicting_listing_is_refused_when_added() {
        let fixture = Fixture::new();
        let inner = fixture.root.join("skills");
        fs::write(fixture.root.join("common.md"), "outer document").unwrap();
        fs::write(inner.join("common.md"), "inner document").unwrap();
        let outer_grant = fixture.declaration("common.md", &["alpha"]);
        let inner_grant = declaration(&inner, "common.md", &["alpha"]);
        for (first, second, first_content) in [
            (outer_grant.clone(), inner_grant.clone(), "outer document"),
            (inner_grant, outer_grant, "inner document"),
        ] {
            let source = add(fixture.source(), first);
            let key = assert_loaded(&source, "alpha").await;
            assert_read(&source, &key, "shared/common.md", first_content).await;
            // Both files exist, both roots contain this loaded skill, and
            // the first declaration works. Only the conflicting second
            // addition is expected to fail, before any subsequent read.
            match source.with_shared_document(second) {
                Err(error) => {
                    assert_eq!(error.kind(), SharedSkillDocumentRefusal::NameForTwoFiles);
                    assert!(
                        error.to_string().contains("shared/common.md"),
                        "collision error must identify its listing: {error}"
                    );
                }
                Ok(_) => panic!("second conflicting declaration was accepted"),
            }
        }
    }

    #[tokio::test]
    async fn a_shared_declaration_does_not_consume_the_sixty_four_own_resource_slots() {
        let fixture = Fixture::new();
        let references = fixture.root.join("skills/alpha/references");
        fs::create_dir_all(&references).unwrap();
        let own: Vec<(String, String)> = (0..64)
            .map(|index| {
                (
                    format!("references/r{index:02}.md"),
                    format!("own resource {index}\n"),
                )
            })
            .collect();
        for (path, content) in &own {
            fs::write(fixture.root.join("skills/alpha").join(path), content).unwrap();
        }
        let own_source = fixture.source().with_skill_resources(names(&["alpha"]));
        let key = assert_loaded(&own_source, "alpha").await;
        let own_listing: Vec<_> = own
            .iter()
            .map(|(path, content)| markdown(path, content))
            .collect();
        assert_eq!(own_source.list_artifacts(&key).await.unwrap(), own_listing);
        let source = add(
            own_source,
            fixture.declaration("docs/common.md", &["alpha"]),
        );
        let mut expected = own_listing;
        expected.push(markdown(LISTED, CONTENT));
        assert_eq!(source.list_artifacts(&key).await.unwrap(), expected);
        for (path, content) in &own {
            assert_read(&source, &key, path, content).await;
        }
        assert_read(&source, &key, LISTED, CONTENT).await;
    }

    #[tokio::test]
    async fn shared_document_size_boundary_and_utf8_are_enforced() {
        let fixture = Fixture::new();
        let limit = 262_144_usize;
        let exact = "x".repeat(limit);
        fs::write(fixture.root.join("exact.md"), &exact).unwrap();
        fs::write(fixture.root.join("large.md"), vec![b'x'; limit + 1]).unwrap();
        fs::write(fixture.root.join("binary.md"), [0xff, 0xfe, 0x00]).unwrap();
        let mut source = fixture.source();
        for document in ["exact.md", "large.md", "binary.md"] {
            source = add(source, fixture.declaration(document, &["alpha"]));
        }
        let key = assert_loaded(&source, "alpha").await;
        assert_read(&source, &key, "shared/exact.md", &exact).await;
        let listed = source.list_artifacts(&key).await.unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|a| (a.path.as_str(), a.byte_length))
                .collect::<Vec<_>>(),
            vec![
                ("shared/binary.md", 3),
                ("shared/exact.md", limit),
                ("shared/large.md", limit + 1)
            ]
        );
        assert_load_refusal(&source, &key, "shared/large.md").await;
        assert_load_refusal(&source, &key, "shared/binary.md").await;
    }
}
