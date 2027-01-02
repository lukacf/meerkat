//! Filesystem skill source.
//!
//! Post-V4: the filesystem source constructs `SkillKey` directly from the
//! configured `source_uuid` plus the on-disk directory slug. There is no
//! legacy "slash path" string parsing — the old `parse_legacy_as_key` path
//! is deleted. A filesystem skill is addressed solely by its
//! `(source_uuid, skill_name)` tuple.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use meerkat_core::skills::{
    SkillArtifact, SkillArtifactContent, SkillDescriptor, SkillDocument, SkillError, SkillFilter,
    SkillKey, SkillName, SkillScope, SkillSource, SourceHealthSnapshot, SourceHealthThresholds,
    SourceUuid, apply_filter, classify_source_health,
};

use crate::parser::{parse_skill_md, parse_skill_parts, split_frontmatter};

/// The directory, inside a skill's own directory, whose Markdown files are
/// that skill's resources.
const RESOURCE_DIRECTORY: &str = "references";

/// The directory name a shared document of a plugin is listed and read
/// under. A skill's own resources are listed under `references`, so the
/// name of a shared document is never the name of one of them.
const SHARED_DOCUMENT_DIRECTORY: &str = "shared";

/// The extension of a resource file.
const RESOURCE_EXTENSION: &str = ".md";

/// Media type of the resources a filesystem skill serves.
const RESOURCE_MIME_TYPE: &str = "text/markdown";

/// The most resources of its own one filesystem skill serves; a skill with
/// more answers an error for the listing and for every read. The same
/// number bounds the shared documents a host declares for one skill: the
/// declaration that would pass it is refused.
pub const MAX_SKILL_RESOURCES: usize = 64;

/// The largest resource, in bytes, a read of a filesystem skill returns; a
/// larger one is listed with its length and its read answers an error.
pub const MAX_SKILL_RESOURCE_BYTES: u64 = 256 * 1024;

/// One resource of a skill: its file name inside the skill's `references`
/// directory and its length when that directory was read.
struct SkillResource {
    name: String,
    byte_length: u64,
}

impl SkillResource {
    /// The path the resource is listed and read under.
    fn path(&self) -> String {
        format!("{RESOURCE_DIRECTORY}/{}", self.name)
    }
}

/// A host's declaration that the skills it names may read one Markdown
/// document of the plugin they belong to, each under its own key.
///
/// A plugin is a directory tree that holds skills and the documents they
/// share. The declaration states three things and grants exactly them: the
/// plugin root, one document by its path inside that root, and the skills
/// that may read it. It is made on the source the skills are loaded from,
/// with [`FilesystemSkillSource::declare_shared_document`] or, in a builder
/// chain, [`FilesystemSkillSource::with_shared_document`]; what is then
/// served, and what is refused, is described there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedSkillDocument {
    plugin_root: PathBuf,
    document: String,
    skills: BTreeSet<SkillName>,
}

/// The rule that refused a declaration of a shared document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SharedSkillDocumentRefusal {
    /// The plugin root is not an absolute path.
    PluginRootNotAbsolute,
    /// The document path is not a relative path of plain names that ends in
    /// a Markdown file name.
    DocumentPath,
    /// The declaration would give one skill one listed name for two files:
    /// the document path is already declared for that skill under another
    /// plugin root.
    NameForTwoFiles,
    /// The declaration would give one skill more shared documents than
    /// [`MAX_SKILL_RESOURCES`].
    TooManyDocuments,
}

/// A declaration of a shared document that was refused: the rule that
/// refused it ([`SharedSkillDocumentError::kind`]) and, as its `Display`,
/// what was declared and why it is refused.
///
/// It converts into [`SkillError::Load`] with the same text, so a caller
/// that returns [`SkillError`] can use `?` on a declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedSkillDocumentError {
    kind: SharedSkillDocumentRefusal,
    message: String,
}

impl SharedSkillDocumentError {
    fn new(kind: SharedSkillDocumentRefusal, message: String) -> Self {
        Self { kind, message }
    }

    /// The rule that refused the declaration.
    pub fn kind(&self) -> SharedSkillDocumentRefusal {
        self.kind
    }
}

impl std::fmt::Display for SharedSkillDocumentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SharedSkillDocumentError {}

impl From<SharedSkillDocumentError> for SkillError {
    fn from(error: SharedSkillDocumentError) -> Self {
        Self::Load(error.message.into())
    }
}

impl SharedSkillDocument {
    /// Declare the document at `document` inside `plugin_root` for `skills`.
    ///
    /// `plugin_root` is an absolute path. `document` is the document's path
    /// relative to it, its parts joined by `/`: every part a plain name (no
    /// empty part, no `.`, no `..`, no backslash), the last one a file name
    /// that ends in `.md` and does not start with a dot. Anything else is
    /// refused ([`SharedSkillDocumentRefusal::PluginRootNotAbsolute`],
    /// [`SharedSkillDocumentRefusal::DocumentPath`]), so no declared path
    /// leaves the root by its spelling. Nothing is read here: what the path
    /// leads to is judged at every listing and every read.
    pub fn new(
        plugin_root: impl Into<PathBuf>,
        document: &str,
        skills: impl IntoIterator<Item = SkillName>,
    ) -> Result<Self, SharedSkillDocumentError> {
        let plugin_root = plugin_root.into();
        if !plugin_root.is_absolute() {
            return Err(SharedSkillDocumentError::new(
                SharedSkillDocumentRefusal::PluginRootNotAbsolute,
                format!(
                    "plugin root '{}' of a shared document is refused: it must be an absolute \
                     path",
                    plugin_root.display()
                ),
            ));
        }
        if !is_document_path(document) {
            return Err(SharedSkillDocumentError::new(
                SharedSkillDocumentRefusal::DocumentPath,
                format!(
                    "shared document path '{document}' is refused: it must be a relative path \
                     whose parts are plain names (no empty part, no '.', no '..', no backslash) \
                     and whose last part ends in '.md' and does not start with a dot"
                ),
            ));
        }
        Ok(Self {
            plugin_root,
            document: document.to_string(),
            skills: skills.into_iter().collect(),
        })
    }

    /// The path the document is listed and read under, by every skill the
    /// declaration names: `shared/` followed by the declared path.
    pub fn resource_path(&self) -> String {
        shared_resource_path(&self.document)
    }
}

/// The path a shared document declared as `document` is listed and read
/// under.
fn shared_resource_path(document: &str) -> String {
    format!("{SHARED_DOCUMENT_DIRECTORY}/{document}")
}

/// Whether `document` is a relative path of plain names to a Markdown file.
fn is_document_path(document: &str) -> bool {
    let plain = |part: &str| {
        !part.is_empty() && part != "." && part != ".." && !part.contains(['\0', '\\'])
    };
    let mut parts = document.split('/');
    parts.next_back().is_some_and(|file_name| {
        plain(file_name) && !file_name.starts_with('.') && file_name.ends_with(RESOURCE_EXTENSION)
    }) && parts.all(plain)
}

/// What the host declared for one shared document under one plugin root.
/// The source keeps the grants by the document's path inside the root.
struct SharedDocumentGrant {
    plugin_root: PathBuf,
    skills: BTreeSet<SkillName>,
}

/// One shared document declared for a skill: the path it is listed and read
/// under, and the opened file or why it is not served.
struct SharedResource {
    path: String,
    document: Result<confined::SharedDocument, confined::Refusal>,
}

/// What the resource answers for one skill are read from.
struct SkillResources {
    /// The skill's own `references` directory, held open, and the resources
    /// in it, when the host named the skill for its own resources.
    own: Option<(confined::ResourceDirectory, Vec<SkillResource>)>,
    /// The shared documents the host declared for the skill, by path.
    shared: Vec<SharedResource>,
}

/// A skill's resources read through directory handles.
///
/// The source root is opened, then the skill's directory relative to that
/// handle, then its `references` directory relative to the skill's handle,
/// then a resource relative to the `references` handle. No step follows a
/// link, and no path is resolved by name a second time: what a resource is
/// (a regular file, its length) is read from the opened file itself. So a
/// resource is always a file inside the named skill's own directory, and a
/// link anywhere on the way is refused, wherever it leads.
///
/// A shared document is read the same way from the plugin root the host
/// declared. The root is opened by the declared path, as a source's root
/// is; then every part of the document's declared path is opened relative
/// to the handle before it, none through a link. So a shared document is
/// always a regular file inside the declared plugin root. Whether a skill
/// belongs to that plugin is read from the directories themselves: the
/// skill's directory, held open, is asked for its parents until one of
/// them is the opened root, by device and inode and never by path text.
#[cfg(unix)]
mod confined {
    use std::io::Read;
    use std::os::fd::OwnedFd;
    use std::path::Path;

    use meerkat_core::skills::{SkillError, SkillKey};
    use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat};
    use rustix::io::Errno;

    use super::{
        MAX_SKILL_RESOURCE_BYTES, MAX_SKILL_RESOURCES, RESOURCE_DIRECTORY, RESOURCE_EXTENSION,
        SkillResource,
    };

    /// The `references` directory of one skill, held open.
    pub(super) struct ResourceDirectory {
        /// `None` when the skill has no `references` directory.
        directory: Option<OwnedFd>,
    }

    /// A directory, never a link to one.
    fn directory_flags() -> OFlags {
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
    }

    /// A file that is opened without following a link and without waiting
    /// for the other end of a pipe.
    fn file_flags() -> OFlags {
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC
    }

    fn load_error(message: String) -> SkillError {
        SkillError::Load(message.into())
    }

    /// What the entry `name` of `directory` itself is, without following it.
    fn entry_type(directory: &OwnedFd, name: &str) -> Result<Option<FileType>, Errno> {
        match rustix::fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => Ok(Some(FileType::from_raw_mode(stat.st_mode))),
            Err(Errno::NOENT) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// The flags a root is opened with, a source's and a plugin's alike: the
    /// path is the host's own declaration, so a link in it is followed.
    fn root_flags() -> OFlags {
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC
    }

    /// Open the directory of the skill `key` under the source root `root`:
    /// a directory of the source itself, never a link to one.
    fn open_skill_directory(key: &SkillKey, root: &Path) -> Result<OwnedFd, SkillError> {
        let root = rustix::fs::open(root, root_flags(), Mode::empty())
            .map_err(|err| load_error(format!("open the source of skill {key}: {err}")))?;
        let slug = key.skill_name.as_str();
        rustix::fs::openat(&root, slug, directory_flags(), Mode::empty()).map_err(|err| {
            match entry_type(&root, slug) {
                Ok(Some(FileType::Symlink)) => load_error(format!(
                    "the directory of skill {key} is a link; its resources are not served"
                )),
                _ => load_error(format!("open the directory of skill {key}: {err}")),
            }
        })
    }

    /// Read the opened regular file `file` whole, as the resource `path` of
    /// the skill `key`. `byte_length` is its length by the opened file's own
    /// account. Refuses a resource longer than [`MAX_SKILL_RESOURCE_BYTES`]
    /// and one that is not UTF-8.
    fn read_regular_file(
        key: &SkillKey,
        path: &str,
        file: OwnedFd,
        byte_length: Option<u64>,
    ) -> Result<String, SkillError> {
        let too_long = || {
            load_error(format!(
                "resource '{path}' of skill {key} is longer than the limit of \
                 {MAX_SKILL_RESOURCE_BYTES} bytes"
            ))
        };
        if byte_length.is_none_or(|length| length > MAX_SKILL_RESOURCE_BYTES) {
            return Err(too_long());
        }
        let mut bytes = Vec::new();
        std::fs::File::from(file)
            .take(MAX_SKILL_RESOURCE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|err| load_error(format!("read resource '{path}' of skill {key}: {err}")))?;
        if !u64::try_from(bytes.len()).is_ok_and(|length| length <= MAX_SKILL_RESOURCE_BYTES) {
            return Err(too_long());
        }
        String::from_utf8(bytes).map_err(|_| {
            load_error(format!(
                "resource '{path}' of skill {key} is not valid UTF-8"
            ))
        })
    }

    impl ResourceDirectory {
        /// Open the `references` directory of the skill `key` under the
        /// source root `root`.
        pub(super) fn open(key: &SkillKey, root: &Path) -> Result<Self, SkillError> {
            let skill = open_skill_directory(key, root)?;
            let directory = match rustix::fs::openat(
                &skill,
                RESOURCE_DIRECTORY,
                directory_flags(),
                Mode::empty(),
            ) {
                Ok(directory) => Some(directory),
                Err(err) => match entry_type(&skill, RESOURCE_DIRECTORY) {
                    // No such directory, or a file of that name: the
                    // skill has no resources.
                    Ok(None) => None,
                    Ok(Some(FileType::Symlink)) => {
                        return Err(load_error(format!(
                            "the {RESOURCE_DIRECTORY} directory of skill {key} is a link; its \
                                 resources are not served"
                        )));
                    }
                    Ok(Some(FileType::Directory)) | Err(_) => {
                        return Err(load_error(format!(
                            "open the {RESOURCE_DIRECTORY} directory of skill {key}: {err}"
                        )));
                    }
                    Ok(Some(_)) => None,
                },
            };
            Ok(Self { directory })
        }

        /// The resources, sorted by name: the entries that are themselves
        /// regular files, whose name ends in `.md` and does not start with a
        /// dot. An entry that is a link is not a resource.
        pub(super) fn list(&self, key: &SkillKey) -> Result<Vec<SkillResource>, SkillError> {
            let Some(directory) = &self.directory else {
                return Ok(Vec::new());
            };
            let unreadable =
                |err: Errno| load_error(format!("read the resources of skill {key}: {err}"));
            let mut resources = Vec::new();
            for entry in Dir::read_from(directory).map_err(unreadable)? {
                let entry = entry.map_err(unreadable)?;
                let Ok(name) = entry.file_name().to_str() else {
                    continue;
                };
                if name.starts_with('.') || !name.ends_with(RESOURCE_EXTENSION) {
                    continue;
                }
                let Ok(stat) = rustix::fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)
                else {
                    continue;
                };
                match FileType::from_raw_mode(stat.st_mode) {
                    FileType::RegularFile => {}
                    FileType::Symlink => {
                        tracing::warn!(
                            skill = %key,
                            resource = name,
                            "skipping skill resource: it is a link"
                        );
                        continue;
                    }
                    _ => continue,
                }
                resources.push(SkillResource {
                    name: name.to_string(),
                    byte_length: u64::try_from(stat.st_size).unwrap_or(0),
                });
            }
            if resources.len() > MAX_SKILL_RESOURCES {
                return Err(load_error(format!(
                    "skill {key} has {} resources, more than the limit of {MAX_SKILL_RESOURCES}",
                    resources.len()
                )));
            }
            resources.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(resources)
        }

        /// Read one listed resource whole. The file is opened relative to
        /// the held directory without following a link, and what it is and
        /// how long it is are read from the opened file. Refuses anything
        /// but a regular file, a resource longer than
        /// [`MAX_SKILL_RESOURCE_BYTES`] and one that is not UTF-8.
        pub(super) fn read(
            &self,
            key: &SkillKey,
            resource: &SkillResource,
        ) -> Result<String, SkillError> {
            let path = resource.path();
            let unreadable =
                |err: Errno| load_error(format!("read resource '{path}' of skill {key}: {err}"));
            let Some(directory) = &self.directory else {
                return Err(load_error(format!("skill {key} has no resource '{path}'")));
            };
            let file = rustix::fs::openat(
                directory,
                resource.name.as_str(),
                file_flags(),
                Mode::empty(),
            )
            .map_err(unreadable)?;
            let stat = rustix::fs::fstat(&file).map_err(unreadable)?;
            if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
                return Err(load_error(format!(
                    "resource '{path}' of skill {key} is not a regular file"
                )));
            }
            read_regular_file(key, &path, file, u64::try_from(stat.st_size).ok())
        }
    }

    /// What an entry on the way to a shared document is, when it is not
    /// what the walk needs there: a directory on the way, a regular file at
    /// the end.
    pub(super) enum Entry {
        Missing,
        Link,
        OtherKind,
        Unopened(Errno),
    }

    impl Entry {
        /// What the entry `name` of `directory` is, read without following
        /// it, after it did not open with `err`. `wanted` is the kind the
        /// walk needed there.
        fn of(directory: &OwnedFd, name: &str, wanted: FileType, err: Errno) -> Self {
            match entry_type(directory, name) {
                Ok(None) => Self::Missing,
                Ok(Some(FileType::Symlink)) => Self::Link,
                Ok(Some(kind)) if kind != wanted => Self::OtherKind,
                Ok(Some(_)) | Err(_) => Self::Unopened(err),
            }
        }
    }

    /// Why a shared document the host declared for a skill is not served.
    pub(super) enum Refusal {
        /// The host does not trust the plugin root: a confined process
        /// could change what is read there or below it.
        UntrustedPluginRoot,
        /// The host does not trust the document's path.
        UntrustedDocument,
        /// The plugin root does not open as a directory.
        PluginRoot(Errno),
        /// Where the skill's directory lies could not be read.
        SkillPlace(Errno),
        /// The skill's directory is neither the plugin root nor below it,
        /// so the skill is no skill of that plugin.
        SkillOutsidePluginRoot,
        /// A part of the declared path before the last is no directory of
        /// the plugin.
        Directory { name: String, entry: Entry },
        /// The last part of the declared path is no regular file.
        Document(Entry),
    }

    impl std::fmt::Display for Refusal {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::UntrustedPluginRoot => {
                    f.write_str("a confined process can change files under the plugin root")
                }
                Self::UntrustedDocument => f.write_str("a confined process can change it"),
                Self::PluginRoot(err) => write!(f, "the plugin root cannot be opened: {err}"),
                Self::SkillPlace(err) => {
                    write!(f, "where the skill's directory lies cannot be read: {err}")
                }
                Self::SkillOutsidePluginRoot => {
                    f.write_str("the skill's directory is not inside the plugin root")
                }
                Self::Directory { name, entry } => match entry {
                    Entry::Missing => write!(f, "'{name}' on its path does not exist"),
                    Entry::Link => write!(f, "'{name}' on its path is a link"),
                    Entry::OtherKind => write!(f, "'{name}' on its path is not a directory"),
                    Entry::Unopened(err) => {
                        write!(f, "'{name}' on its path cannot be opened: {err}")
                    }
                },
                Self::Document(entry) => match entry {
                    Entry::Missing => f.write_str("it does not exist"),
                    Entry::Link => f.write_str("it is a link"),
                    Entry::OtherKind => f.write_str("it is not a regular file"),
                    Entry::Unopened(err) => write!(f, "it cannot be opened: {err}"),
                },
            }
        }
    }

    /// Whether two stats are of one directory: one inode on one device.
    fn same_directory(a: &Stat, b: &Stat) -> bool {
        a.st_dev == b.st_dev && a.st_ino == b.st_ino
    }

    /// The most parents asked for on the way up from a skill's directory.
    const MAX_PARENTS: usize = 256;

    /// Whether the directory `inner` is the directory `outer` or lies below
    /// it. It is read from the directories themselves and never from the
    /// text of a path, which a volume may fold: `inner` is asked for itself,
    /// then for its parent, that one's parent and so on, until one of them
    /// is `outer` (the same inode on the same device) or the top, which is
    /// its own parent, is reached. A parent is never a link.
    fn lies_inside(inner: &OwnedFd, outer: &Stat) -> Result<bool, Errno> {
        let mut path = String::from(".");
        let mut below: Option<Stat> = None;
        for _ in 0..=MAX_PARENTS {
            let stat = rustix::fs::statat(inner, path.as_str(), AtFlags::empty())?;
            if same_directory(&stat, outer) {
                return Ok(true);
            }
            if below
                .as_ref()
                .is_some_and(|below| same_directory(below, &stat))
            {
                return Ok(false);
            }
            below = Some(stat);
            path.push_str("/..");
        }
        Ok(false)
    }

    /// The directory of one skill, held open: a directory of the source
    /// itself, never a link to one.
    pub(super) struct SkillDirectory {
        directory: OwnedFd,
    }

    impl SkillDirectory {
        /// Open the directory of the skill `key` under the source root
        /// `root`. A skill whose directory is a link is refused, for a
        /// shared document as for its own resources.
        pub(super) fn open(key: &SkillKey, root: &Path) -> Result<Self, SkillError> {
            open_skill_directory(key, root).map(|directory| Self { directory })
        }

        /// Open the document declared as `document` inside `plugin_root`
        /// for this skill.
        ///
        /// The plugin root is opened by the path the host declared, as a
        /// source's root is: a link in that path is followed. The skill's
        /// directory must be that directory or lie below it (`lies_inside`):
        /// a skill anywhere else is no skill of that plugin. The document is
        /// then opened from the root's handle, one
        /// part of the declared path after the other, none through a link,
        /// and what it is and how long it is are read from the opened file.
        /// Where `untrusted` names the plugin root with everything under
        /// it, or the document, nothing is opened.
        pub(super) fn shared_document(
            &self,
            plugin_root: &Path,
            document: &str,
            untrusted: Option<&crate::UntrustedPaths>,
        ) -> Result<SharedDocument, Refusal> {
            if let Some(untrusted) = untrusted {
                if untrusted(plugin_root, true) {
                    return Err(Refusal::UntrustedPluginRoot);
                }
                if untrusted(&plugin_root.join(document), false) {
                    return Err(Refusal::UntrustedDocument);
                }
            }
            let root = rustix::fs::open(plugin_root, root_flags(), Mode::empty())
                .map_err(Refusal::PluginRoot)?;
            let root_stat = rustix::fs::fstat(&root).map_err(Refusal::PluginRoot)?;
            if !lies_inside(&self.directory, &root_stat).map_err(Refusal::SkillPlace)? {
                return Err(Refusal::SkillOutsidePluginRoot);
            }
            let (directories, file_name) = document
                .rsplit_once('/')
                .map_or((None, document), |(directories, file_name)| {
                    (Some(directories), file_name)
                });
            let mut directory = root;
            for part in directories
                .into_iter()
                .flat_map(|directories| directories.split('/'))
            {
                directory = rustix::fs::openat(&directory, part, directory_flags(), Mode::empty())
                    .map_err(|err| Refusal::Directory {
                        name: part.to_string(),
                        entry: Entry::of(&directory, part, FileType::Directory, err),
                    })?;
            }
            let file = rustix::fs::openat(&directory, file_name, file_flags(), Mode::empty())
                .map_err(|err| {
                    Refusal::Document(Entry::of(&directory, file_name, FileType::RegularFile, err))
                })?;
            let stat =
                rustix::fs::fstat(&file).map_err(|err| Refusal::Document(Entry::Unopened(err)))?;
            if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
                return Err(Refusal::Document(Entry::OtherKind));
            }
            Ok(SharedDocument {
                file,
                byte_length: u64::try_from(stat.st_size).ok(),
            })
        }
    }

    /// One shared document of a plugin, held open.
    pub(super) struct SharedDocument {
        file: OwnedFd,
        /// The length by the opened file's own account.
        byte_length: Option<u64>,
    }

    impl SharedDocument {
        /// The document's length, as listed.
        pub(super) fn byte_length(&self) -> u64 {
            self.byte_length.unwrap_or(0)
        }

        /// Read the opened document whole, as the resource `path` of the
        /// skill `key`, within the bounds of a skill's own resources.
        pub(super) fn read(self, key: &SkillKey, path: &str) -> Result<String, SkillError> {
            read_regular_file(key, path, self.file, self.byte_length)
        }
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    mod tests {
        use super::*;

        /// A directory is one inode on one device, and `same_directory`
        /// needs both. Inode numbers repeat between file systems (the top of
        /// every tmpfs has the same one), so a plugin root on another file
        /// system can carry the inode number of a directory above a skill:
        /// judged by the inode alone, that skill would lie inside it.
        #[test]
        fn same_directory_needs_the_device_and_the_inode_to_agree() {
            let tmp = tempfile::tempdir().unwrap();
            let directory = rustix::fs::stat(tmp.path()).unwrap();
            let unchanged = directory;
            let mut on_another_device = directory;
            on_another_device.st_dev = directory.st_dev.wrapping_add(1);
            let mut another_inode = directory;
            another_inode.st_ino = directory.st_ino.wrapping_add(1);

            assert!(same_directory(&directory, &unchanged));
            assert!(
                !same_directory(&directory, &on_another_device),
                "the same inode number on another device is another directory"
            );
            assert!(!same_directory(&on_another_device, &directory));
            assert!(
                !same_directory(&directory, &another_inode),
                "another inode on the same device is another directory"
            );
            assert!(!same_directory(&another_inode, &directory));
        }
    }
}

/// Without directory handles a resource cannot be confined to the skill's
/// own directory, nor a shared document to its plugin root, so nothing is
/// served.
#[cfg(not(unix))]
mod confined {
    use std::path::Path;

    use meerkat_core::skills::{SkillError, SkillKey};

    use super::SkillResource;

    pub(super) struct ResourceDirectory;

    fn unsupported(key: &SkillKey) -> SkillError {
        SkillError::Load(
            format!("the resources of skill {key} are not served on this platform").into(),
        )
    }

    impl ResourceDirectory {
        pub(super) fn open(key: &SkillKey, _root: &Path) -> Result<Self, SkillError> {
            Err(unsupported(key))
        }

        pub(super) fn list(&self, key: &SkillKey) -> Result<Vec<SkillResource>, SkillError> {
            Err(unsupported(key))
        }

        pub(super) fn read(
            &self,
            key: &SkillKey,
            _resource: &SkillResource,
        ) -> Result<String, SkillError> {
            Err(unsupported(key))
        }
    }

    /// The directory of one skill, held open. None is opened on this
    /// platform: every skill is refused, as `ResourceDirectory::open`
    /// refuses it.
    pub(super) enum SkillDirectory {}

    impl SkillDirectory {
        pub(super) fn open(key: &SkillKey, _root: &Path) -> Result<Self, SkillError> {
            Err(unsupported(key))
        }

        pub(super) fn shared_document(
            &self,
            _plugin_root: &Path,
            _document: &str,
            _untrusted: Option<&crate::UntrustedPaths>,
        ) -> Result<SharedDocument, Refusal> {
            match *self {}
        }
    }

    /// Why a shared document is not served. No skill's directory is opened
    /// on this platform, so none is ever given.
    pub(super) enum Refusal {}

    impl std::fmt::Display for Refusal {
        fn fmt(&self, _f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match *self {}
        }
    }

    /// An opened shared document. None exists on this platform.
    pub(super) enum SharedDocument {}

    impl SharedDocument {
        pub(super) fn byte_length(&self) -> u64 {
            match *self {}
        }

        pub(super) fn read(self, _key: &SkillKey, _path: &str) -> Result<String, SkillError> {
            match self {}
        }
    }
}

/// Filesystem-backed skill source rooted at `root`.
pub struct FilesystemSkillSource {
    root: PathBuf,
    scope: SkillScope,
    source_uuid: SourceUuid,
    thresholds: SourceHealthThresholds,
    health: Arc<RwLock<SourceHealthSnapshot>>,
    previous: RwLock<Arc<ParsedHeaders>>,
    // A shared predicate, which a panic cannot leave half-changed, so the
    // source stays `UnwindSafe` and `RefUnwindSafe`.
    untrusted_targets: Option<std::panic::AssertUnwindSafe<crate::UntrustedPaths>>,
    // The skills whose own Markdown resources the host lets this source
    // serve. Empty unless the host names one.
    resource_skills: BTreeSet<SkillName>,
    // The shared documents the host declared for skills of this source, by
    // their path inside a plugin root: for each path one grant for every
    // plugin root it was declared under, and no skill in two of them. Empty
    // unless the host declares one.
    shared_documents: BTreeMap<String, Vec<SharedDocumentGrant>>,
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
            previous: RwLock::default(),
            untrusted_targets: None,
            resource_skills: BTreeSet::new(),
            shared_documents: BTreeMap::new(),
        }
    }

    /// Let the skill resource tools serve the own Markdown of the skills
    /// `skills` names. A host opts in per source and per skill; a source
    /// built without this call serves no resources of a skill's own, as
    /// before. The tools serve resources only for a skill the session may
    /// load, through a handle confined to the skill's directory.
    ///
    /// For a named skill this source loads, the resource listing is the
    /// regular files `references/*.md` directly inside the skill's own
    /// directory (no name starting with a dot), each as
    /// `references/<name>.md`, and a read returns the content of a path
    /// equal to a listed one. A named skill with no such file answers an
    /// empty listing.
    ///
    /// Nothing else is served by this call. A skill the host named neither
    /// here nor in a shared document
    /// ([`FilesystemSkillSource::with_shared_document`]), a key of another
    /// source and a skill this source does not load answer
    /// [`SkillError::NotFound`], as a source without resources does, and so
    /// does every key of a source that carries the builtin source id. Links
    /// are not served: the skill's directory and its `references` directory
    /// are opened as directories of the source itself, and one that is a
    /// link answers [`SkillError::Load`]; an entry that is a link is not a
    /// resource, also when it leads to a file of the skill itself. On a
    /// target that is neither Unix nor wasm32 (Windows among them) nothing
    /// is served: every named skill answers [`SkillError::Load`] there. On
    /// wasm32 this source is not built. A read
    /// of any path that is not a listed one (a file of another skill, a
    /// document beside the skills that the host did not declare, a path
    /// with `..`, an absolute path) answers
    /// [`SkillError::Load`], and so do a skill with more than
    /// [`MAX_SKILL_RESOURCES`] resources, a resource longer than
    /// [`MAX_SKILL_RESOURCE_BYTES`] and one that is not UTF-8.
    #[must_use]
    pub fn with_skill_resources(mut self, skills: impl IntoIterator<Item = SkillName>) -> Self {
        self.resource_skills.extend(skills);
        self
    }

    /// Let the skills a declaration names read one Markdown document of the
    /// plugin they belong to, each under its own key. A source on which no
    /// document is declared serves no shared document, as before.
    ///
    /// The declaration is judged here and changes the source only when it
    /// is taken. A refused one leaves the source exactly as it was, with
    /// the documents declared before it, the skills named for their own
    /// resources and every skill the source loads, so whoever builds the
    /// source can declare in a loop and go on after a refusal.
    /// [`FilesystemSkillSource::with_shared_document`] is the same call for
    /// a builder chain.
    ///
    /// Several declarations may be made on one source: for several
    /// documents, for several plugins, and for one skill more than once. A
    /// declaration of a plugin root and a document that are already declared
    /// adds its skills to those named before. Two kinds of declaration are
    /// refused: one that would give a skill one listed name for two files,
    /// the same document path under another plugin root
    /// ([`SharedSkillDocumentRefusal::NameForTwoFiles`]), and one that would
    /// give a skill more than [`MAX_SKILL_RESOURCES`] shared documents
    /// ([`SharedSkillDocumentRefusal::TooManyDocuments`]). A plugin root is
    /// compared as it is written when declarations are put together, so
    /// declare a plugin root by one spelling: the same directory by another
    /// spelling is another root here, served to another skill and refused
    /// for a skill that already has the document's name.
    ///
    /// For a skill the declaration names and this source loads, the
    /// resource listing shows the document as `shared/<document>`,
    /// `<document>` being the declared path inside the plugin root
    /// ([`SharedSkillDocument::resource_path`]), after the skill's own
    /// resources if it is also named with
    /// [`FilesystemSkillSource::with_skill_resources`]; a read of that path
    /// returns the document's content. A skill's own resources are listed
    /// under `references/`, so the two names cannot collide. The
    /// declaration serves nothing of the skill's own directory and takes
    /// nothing from it: the skill's own resources are listed and read as
    /// without the declaration.
    ///
    /// The grant is exact. A skill the declaration does not name neither
    /// lists nor reads the document, also when it is a skill of the same
    /// source: it answers what it answered without the declaration. Only
    /// the listed path reads the document, compared as it is written; no
    /// other file of the plugin is served, and the document's location
    /// relative to the skill (a path with `..`) is refused as before.
    ///
    /// Each named skill is judged by where its own directory lies. The
    /// skill must have a directory of its own in this source, not a link to
    /// one, and that directory must be the declared plugin root or lie
    /// below it; the source's directory may lie inside the plugin root or
    /// above it. This is read from the directories themselves (device and
    /// inode), not from the text of the two paths. A named skill anywhere
    /// else is no skill of that plugin and is served nothing by the
    /// declaration.
    ///
    /// The plugin root is opened by the path that was declared, as the
    /// source's own directory is, so a link in that path is followed. Below
    /// the root no link is: the document is opened from the root one part
    /// of the declared path after the other, so it is always a regular file
    /// inside the plugin root, and a document that is a link, or that lies
    /// behind a directory that is a link, is not served, wherever the link
    /// leads. The declaration names a path, not a content: whoever can
    /// write under the plugin root decides what is read, and a hard link to
    /// a file elsewhere cannot be told from a file. A source that judges
    /// links by untrusted paths
    /// ([`FilesystemSkillSource::with_untrusted_targets`]) asks them here
    /// too, and serves no document when they name the plugin root with what
    /// is under it, or the document.
    ///
    /// A declared document that is not served (it does not exist, it is no
    /// regular file, a link is on its path, the skill is not inside the
    /// plugin root) is left out of the listing with a warning in the log,
    /// and a read of its path answers [`SkillError::Load`] with the cause.
    /// Nothing else is lost: the skill's other resources, the other skills
    /// and the other sources answer as before. A skill named only in
    /// declarations whose documents are all left out answers an empty
    /// listing. Nothing is remembered between calls: every listing and
    /// every read opens the document anew. The bounds of a read of a
    /// skill's own resource hold: a document longer than
    /// [`MAX_SKILL_RESOURCE_BYTES`] is listed with its length and its read
    /// answers an error, as does one that is not UTF-8. On a target that is
    /// neither Unix nor wasm32 nothing is served.
    pub fn declare_shared_document(
        &mut self,
        document: SharedSkillDocument,
    ) -> Result<(), SharedSkillDocumentError> {
        let SharedSkillDocument {
            plugin_root,
            document,
            skills,
        } = document;
        let refused = |kind: SharedSkillDocumentRefusal, cause: String| {
            SharedSkillDocumentError::new(
                kind,
                format!(
                    "shared document '{}' is refused: {cause}",
                    shared_resource_path(&document)
                ),
            )
        };
        // Both refusals are decided before anything of the source changes.
        let declared = self
            .shared_documents
            .get(&document)
            .map_or(&[][..], Vec::as_slice);
        // One listed name of one skill cannot stand for two files.
        for grant in declared
            .iter()
            .filter(|grant| grant.plugin_root != plugin_root)
        {
            if let Some(skill) = grant.skills.intersection(&skills).next() {
                return Err(refused(
                    SharedSkillDocumentRefusal::NameForTwoFiles,
                    format!(
                        "skill '{}' already reads a document of that name under the plugin \
                         root '{}', and one name cannot stand for a second file under '{}'",
                        skill.as_str(),
                        grant.plugin_root.display(),
                        plugin_root.display()
                    ),
                ));
            }
        }
        let same_root = declared
            .iter()
            .find(|grant| grant.plugin_root == plugin_root);
        for skill in &skills {
            if same_root.is_some_and(|grant| grant.skills.contains(skill)) {
                continue;
            }
            let held = self
                .shared_documents
                .values()
                .flatten()
                .filter(|grant| grant.skills.contains(skill))
                .count();
            if held >= MAX_SKILL_RESOURCES {
                return Err(refused(
                    SharedSkillDocumentRefusal::TooManyDocuments,
                    format!(
                        "skill '{}' already has {MAX_SKILL_RESOURCES} shared documents, the \
                         most one skill is served",
                        skill.as_str()
                    ),
                ));
            }
        }
        let grants = self.shared_documents.entry(document).or_default();
        match grants
            .iter_mut()
            .find(|grant| grant.plugin_root == plugin_root)
        {
            Some(grant) => grant.skills.extend(skills),
            None => grants.push(SharedDocumentGrant {
                plugin_root,
                skills,
            }),
        }
        Ok(())
    }

    /// [`FilesystemSkillSource::declare_shared_document`] for a builder
    /// chain: the source with the declaration taken. A refused declaration
    /// answers the same error, and the source is dropped with it; to keep a
    /// source after a refusal, as in a loop over several declarations, use
    /// the declaring form.
    pub fn with_shared_document(
        mut self,
        document: SharedSkillDocument,
    ) -> Result<Self, SharedSkillDocumentError> {
        self.declare_shared_document(document)?;
        Ok(self)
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
        Self::collect_skill_directories(base, &mut out);
        out
    }

    fn collect_skill_directories(base: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(base) else {
            return;
        };
        for entry in entries.flatten() {
            // Reuse the type returned by this directory walk. Links and
            // unknown types still need the original target-following check.
            let path = match entry.file_type() {
                Ok(kind) if kind.is_file() => continue,
                Ok(kind) if kind.is_dir() => entry.path(),
                _ => {
                    let path = entry.path();
                    if !path.is_dir() {
                        continue;
                    }
                    path
                }
            };
            if path.join("SKILL.md").is_file() {
                out.push(path);
            } else {
                Self::collect_skill_directories(&path, out);
            }
        }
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

    /// What the resource answers for `key` are read from, when the host
    /// named the skill, for its own resources or in a shared document, and
    /// this source loads it: its own resources, sorted by name, with the
    /// handle they are read through, and the shared documents declared for
    /// it, sorted by path, each opened or with the cause it is not served.
    /// [`SkillError::NotFound`] otherwise: a skill the host did not name has
    /// no resource listing here, exactly as in a source that serves no
    /// resources. A source that carries the builtin source id serves none:
    /// that id belongs to the embedded skills.
    async fn skill_resources(&self, key: &SkillKey) -> Result<SkillResources, SkillError> {
        if key.source_uuid != self.source_uuid || self.source_uuid == SourceUuid::builtin() {
            return Err(SkillError::NotFound { key: key.clone() });
        }
        let named_for_own = self.resource_skills.contains(&key.skill_name);
        // For each declared document path, the one grant that names the
        // skill: no skill is named under two plugin roots for one path.
        let declared: Vec<(&String, &SharedDocumentGrant)> = self
            .shared_documents
            .iter()
            .filter_map(|(document, grants)| {
                grants
                    .iter()
                    .find(|grant| grant.skills.contains(&key.skill_name))
                    .map(|grant| (document, grant))
            })
            .collect();
        if !named_for_own && declared.is_empty() {
            return Err(SkillError::NotFound { key: key.clone() });
        }
        // The skill must be one this source loads: its directory directly
        // under the root, `SKILL.md` present and parsing, not linked to a
        // path the host does not trust.
        self.load(key).await?;
        let own = if named_for_own {
            let directory = confined::ResourceDirectory::open(key, &self.root)?;
            let resources = directory.list(key)?;
            Some((directory, resources))
        } else {
            None
        };
        let shared = if declared.is_empty() {
            Vec::new()
        } else {
            let skill = confined::SkillDirectory::open(key, &self.root)?;
            let untrusted = self
                .untrusted_targets
                .as_ref()
                .map(|untrusted| &untrusted.0);
            declared
                .into_iter()
                .map(|(document, grant)| SharedResource {
                    path: shared_resource_path(document),
                    document: skill.shared_document(&grant.plugin_root, document, untrusted),
                })
                .collect()
        };
        Ok(SkillResources { own, shared })
    }
}

// A carrier with preloads lists this source twice. Use the discovery index
// only to locate a candidate. A hit requires both the same key and identical
// parser input after a fresh trust check and full UTF-8 read. A reordered
// directory or concurrent scan can therefore only cost a cache miss.
struct ParsedHeader {
    yaml: Box<str>,
    descriptor: SkillDescriptor,
}

type ParsedHeaders = Vec<Option<Arc<ParsedHeader>>>;
const MAX_PARSED_HEADERS: usize = 1024;
const MAX_HEADER_BYTES_TO_RETAIN: usize = 4096;

impl ParsedHeader {
    fn fits_budget(yaml: &str, descriptor: &SkillDescriptor) -> bool {
        // A short YAML alias may expand into many long owned strings. Charge
        // their cloned lengths, plus the cache slot, Arc counts and collection
        // storage. Allow space for each IndexMap bucket's hash and a sparse
        // index table, including control bytes. This is a retention estimate,
        // independent of the allocator's per-allocation rounding.
        let mut bytes = size_of::<Self>()
            + 3 * size_of::<usize>()
            + yaml.len()
            + descriptor.key.skill_name.as_str().len()
            + descriptor.name.len()
            + descriptor.description.len()
            + descriptor.source_name.len()
            + size_of_val(descriptor.capability_requirements.as_slice())
            + descriptor.metadata.capacity() * size_of::<(String, String, [usize; 4])>();
        for (key, value) in &descriptor.metadata {
            bytes += key.len() + value.len();
        }
        for requirement in &descriptor.capability_requirements {
            bytes += requirement.as_str().len();
        }
        bytes <= MAX_HEADER_BYTES_TO_RETAIN
    }
}

enum ScanFailure {
    Untrusted,
    InvalidSlug,
    Read(std::io::Error),
    Parse(SkillError),
}

type ScannedSkill = Result<(SkillDescriptor, Option<Arc<ParsedHeader>>), ScanFailure>;

#[derive(Default)]
struct SkillListing {
    headers: ParsedHeaders,
    descriptors: Vec<SkillDescriptor>,
    invalid: u32,
    total: u32,
}

impl SkillListing {
    fn record(&mut self, dir: &Path, index: usize, result: ScannedSkill) {
        let mut header = None;
        if !matches!(result, Err(ScanFailure::Untrusted)) {
            self.total = self.total.saturating_add(1);
            if result.is_err() {
                self.invalid = self.invalid.saturating_add(1);
            }
        }
        match result {
            Ok((descriptor, cached)) => {
                self.descriptors.push(descriptor);
                header = cached;
            }
            Err(ScanFailure::Untrusted) => tracing::warn!(
                ?dir,
                "skipping filesystem skill: it links to a path a confined process can change"
            ),
            Err(ScanFailure::InvalidSlug) => {
                tracing::warn!(?dir, "skipping filesystem skill: invalid directory slug");
            }
            Err(ScanFailure::Read(err)) => {
                tracing::warn!(?dir, "skipping unreadable filesystem skill: {err}");
            }
            Err(ScanFailure::Parse(err)) => {
                tracing::warn!(?dir, "skipping filesystem skill: {err}");
            }
        }
        if index < MAX_PARSED_HEADERS {
            self.headers.push(header);
        }
    }
}

fn read_skill(dir: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(dir.join("SKILL.md"))
}

impl FilesystemSkillSource {
    fn scan_directory(
        &self,
        dir: &Path,
        index: usize,
        previous: &ParsedHeaders,
        read: &impl Fn(&Path) -> std::io::Result<String>,
    ) -> ScannedSkill {
        if self.links_to_untrusted(dir) {
            return Err(ScanFailure::Untrusted);
        }
        let key = self
            .skill_key_for_dir(dir)
            .ok_or(ScanFailure::InvalidSlug)?;
        let content = read(dir).map_err(ScanFailure::Read)?;
        let (yaml, _) = split_frontmatter(&content).map_err(ScanFailure::Parse)?;
        if let Some(Some(parsed)) = previous.get(index)
            && parsed.descriptor.key == key
            && parsed.yaml.as_ref() == yaml
        {
            return Ok((parsed.descriptor.clone(), Some(Arc::clone(parsed))));
        }
        let expected = key.skill_name.as_str();
        let doc = parse_skill_parts(key.clone(), self.scope, (yaml, ""), Some(expected))
            .map_err(ScanFailure::Parse)?;
        let header = (index < MAX_PARSED_HEADERS
            && ParsedHeader::fits_budget(yaml, &doc.descriptor))
        .then(|| {
            Arc::new(ParsedHeader {
                yaml: yaml.into(),
                descriptor: doc.descriptor.clone(),
            })
        });
        Ok((doc.descriptor, header))
    }

    fn scan_directories(
        &self,
        dirs: &[PathBuf],
        start: usize,
        workers: usize,
        read: &(impl Fn(&Path) -> std::io::Result<String> + Sync),
    ) -> SkillListing {
        // Never hold the lock during I/O, parsing or a host callback.
        let previous = self
            .previous
            .read()
            .map(|p| Arc::clone(&p))
            .unwrap_or_default();
        let scan = |i, path: &Path| self.scan_directory(path, start + i, &previous, read);
        let count = dirs.len().min(MAX_PARSED_HEADERS.saturating_sub(start));
        let mut listing = SkillListing {
            headers: Vec::with_capacity(count),
            descriptors: Vec::with_capacity(dirs.len()),
            ..SkillListing::default()
        };
        if workers == 1 {
            for (i, dir) in dirs.iter().enumerate() {
                listing.record(dir, start + i, scan(i, dir));
            }
            return listing;
        }

        // A scan can run out of file descriptors when several workers open
        // skills at once. Join all workers before retrying just the failed
        // reads serially. Emit diagnostics in discovery order on the caller,
        // where the original tracing dispatcher and span are still active.
        let batches = Self::scan_partitioned(dirs, workers, scan);
        for (i, result) in batches.into_iter().flatten().enumerate() {
            let dir = &dirs[i];
            let result = match result {
                Err(ScanFailure::Read(_)) => scan(i, dir),
                other => other,
            };
            listing.record(dir, start + i, result);
        }
        listing
    }

    fn scan_partitioned(
        dirs: &[PathBuf],
        workers: usize,
        scan: impl Fn(usize, &Path) -> ScannedSkill + Sync,
    ) -> Vec<Vec<ScannedSkill>> {
        // Keep discovery order, including duplicate slugs in nested directories.
        // A failed spawn falls back to scanning just that slice on this thread.
        let batch = |chunk: &[PathBuf], start: usize| {
            chunk
                .iter()
                .enumerate()
                .map(|(i, dir)| scan(start + i, dir))
                .collect()
        };
        let batch = &batch;
        std::thread::scope(|scope| {
            let (first, rest) = dirs.split_at(dirs.len().div_ceil(workers));
            let handles: Vec<_> = rest
                .chunks(first.len())
                .enumerate()
                .map(|(index, chunk)| {
                    let start = (index + 1) * first.len();
                    let handle = std::thread::Builder::new()
                        .spawn_scoped(scope, move || batch(chunk, start));
                    (chunk, start, handle)
                })
                .collect();
            let mut batches = vec![batch(first, 0)];
            for (chunk, start, handle) in handles {
                batches.push(match handle {
                    Ok(worker) => worker
                        .join()
                        .unwrap_or_else(|e| std::panic::resume_unwind(e)),
                    Err(_) => batch(chunk, start),
                });
            }
            batches
        })
    }

    fn scan_inventory(&self, dirs: &[PathBuf]) -> SkillListing {
        // Bound extra threads across simultaneous agent builds. Never wait for
        // another inventory, or move a host trust predicate off its caller.
        static SCAN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        if dirs.len() >= 32
            && self.untrusted_targets.is_none()
            && let Ok(_guard) = SCAN.try_lock()
            && let Ok(cpus) = std::thread::available_parallelism()
            && cpus.get() > 1
        {
            return self.scan_directories(dirs, 0, cpus.get().min(4), &read_skill);
        }
        self.scan_directories(dirs, 0, 1, &read_skill)
    }
}

impl SkillSource for FilesystemSkillSource {
    async fn list(&self, filter: &SkillFilter) -> Result<Vec<SkillDescriptor>, SkillError> {
        let dirs = Self::discover_skill_directories(&self.root);
        let listing = self.scan_inventory(&dirs);
        if let Ok(mut prior) = self.previous.write() {
            *prior = Arc::new(listing.headers);
        }
        self.record_health(listing.invalid, listing.total);
        if filter.query.is_none() && filter.source_uuid.is_none() {
            Ok(listing.descriptors)
        } else {
            Ok(apply_filter(&listing.descriptors, filter))
        }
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
    /// [`FilesystemSkillSource::with_skill_resources`], then the shared
    /// documents the host declared for it with
    /// [`FilesystemSkillSource::with_shared_document`]; for every other key
    /// the answer of a source that serves no resources. A declared document
    /// that is not served is left out, with a warning in the log.
    async fn list_artifacts(&self, key: &SkillKey) -> Result<Vec<SkillArtifact>, SkillError> {
        let SkillResources { own, shared } = self.skill_resources(key).await?;
        let artifact = |path: String, byte_length: u64| SkillArtifact {
            path,
            mime_type: RESOURCE_MIME_TYPE.to_string(),
            byte_length: usize::try_from(byte_length).unwrap_or(usize::MAX),
        };
        let own = own
            .iter()
            .flat_map(|(_, resources)| resources)
            .map(|resource| artifact(resource.path(), resource.byte_length));
        let shared = shared
            .into_iter()
            .filter_map(|resource| match resource.document {
                Ok(document) => Some(artifact(resource.path, document.byte_length())),
                Err(refusal) => {
                    tracing::warn!(
                        skill = %key,
                        document = %resource.path,
                        "shared document not served: {refusal}"
                    );
                    None
                }
            });
        Ok(own.chain(shared).collect())
    }

    /// The content of one listed resource. The path must equal a listed one.
    /// A resource of the skill's own is read through the same directory
    /// handle the listing was read from, and a shared document from the
    /// file that was opened for the listing: no path is joined to a
    /// directory or resolved by name, so nothing outside the listing can be
    /// named. The path of a declared document that is not served answers
    /// the cause.
    async fn read_artifact(
        &self,
        key: &SkillKey,
        artifact_path: &str,
    ) -> Result<SkillArtifactContent, SkillError> {
        let SkillResources { own, shared } = self.skill_resources(key).await?;
        let own_resource = own.as_ref().and_then(|(directory, resources)| {
            resources
                .iter()
                .find(|resource| resource.path() == artifact_path)
                .map(|resource| (directory, resource))
        });
        let content = if let Some((directory, resource)) = own_resource {
            directory.read(key, resource)?
        } else if let Some(resource) = shared
            .into_iter()
            .find(|resource| resource.path == artifact_path)
        {
            match resource.document {
                Ok(document) => document.read(key, artifact_path)?,
                Err(refusal) => {
                    return Err(SkillError::Load(
                        format!(
                            "shared document '{artifact_path}' of skill {key} is not served: \
                             {refusal}"
                        )
                        .into(),
                    ));
                }
            }
        } else {
            return Err(SkillError::Load(
                format!("skill {key} has no resource '{artifact_path}'").into(),
            ));
        };
        Ok(SkillArtifactContent {
            path: artifact_path.to_string(),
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
    async fn discovery_observes_file_and_directory_replacements_and_stops_at_a_skill() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let source = FilesystemSkillSource::new(root, SkillScope::Project);
        let entry = root.join("plugin");
        std::fs::write(&entry, "ordinary file").unwrap();
        let filter = SkillFilter::default();
        assert!(source.list(&filter).await.unwrap().is_empty());

        std::fs::remove_file(&entry).unwrap();
        write_skill(
            root,
            "plugin/child",
            "---\nname: child\ndescription: child\n---\n",
        );
        std::fs::write(entry.join("README.md"), "sibling").unwrap();
        let children = source.list(&filter).await.unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].name, "child");
        write_skill(
            root,
            "plugin",
            "---\nname: plugin\ndescription: parent\n---\n",
        );
        let parent = source.list(&filter).await.unwrap();
        assert_eq!(parent.len(), 1);
        assert_eq!(parent[0].name, "plugin");
        std::fs::remove_dir_all(&entry).unwrap();
        std::fs::write(entry, "ordinary file again").unwrap();
        assert!(source.list(&filter).await.unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn discovery_follows_group_links_and_ignores_dangling_and_regular_file_links() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        std::fs::create_dir(&root).unwrap();
        write_skill(
            tmp.path(),
            "group/child",
            "---\nname: child\ndescription: child\n---\n",
        );
        symlink("../group", root.join("linked")).unwrap();
        symlink("../group/child/SKILL.md", root.join("file")).unwrap();
        symlink("../absent", root.join("missing")).unwrap();
        assert_eq!(
            FilesystemSkillSource::discover_skill_directories(&root),
            [root.join("linked/child")]
        );
    }

    #[tokio::test]
    async fn repeated_listing_rereads_bytes_and_preserves_slug_validation() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let source = FilesystemSkillSource::new(root, SkillScope::Project);
        let filter = SkillFilter::default();
        let contents = "---\nname: alpha\ndescription: old\n---\none";
        write_skill(root, "alpha", contents);
        let key = source.list(&filter).await.unwrap()[0].key.clone();
        let first = source.previous.read().unwrap()[0].clone().unwrap();
        write_skill(root, "alpha", &contents.replace("one", "two"));
        assert_eq!(source.list(&filter).await.unwrap()[0].description, "old");
        assert!(Arc::ptr_eq(
            &first,
            source.previous.read().unwrap()[0].as_ref().unwrap()
        ));
        assert_eq!(source.load(&key).await.unwrap().body, "two");
        write_skill(root, "alpha", &contents.replace("old", "new"));
        assert_eq!(source.list(&filter).await.unwrap()[0].description, "new");
        // The same header at the same index must not validate a different slug.
        std::fs::rename(root.join("alpha"), root.join("omega")).unwrap();
        assert!(source.list(&filter).await.unwrap().is_empty());
        assert_eq!(source.health_snapshot().await.unwrap().invalid_count, 1);
        std::fs::rename(root.join("omega"), root.join("alpha")).unwrap();
        assert_eq!(source.list(&filter).await.unwrap()[0].description, "new");
        let path = root.join("alpha/SKILL.md");
        let mut invalid = std::fs::read(&path).unwrap();
        invalid.push(0xff);
        std::fs::write(&path, invalid).unwrap();
        assert!(source.list(&filter).await.unwrap().is_empty());
        assert_eq!(source.health_snapshot().await.unwrap().invalid_count, 1);
        write_skill(root, "alpha", contents);
        assert_eq!(source.list(&filter).await.unwrap().len(), 1);
        std::fs::remove_file(path).unwrap();
        assert!(source.list(&filter).await.unwrap().is_empty());
        assert!(source.previous.read().unwrap().is_empty());
    }

    #[tokio::test]
    async fn header_retention_limits_do_not_limit_listing() {
        let tmp = tempfile::tempdir().unwrap();
        let source = FilesystemSkillSource::new(tmp.path(), SkillScope::Project);
        let long = "x".repeat(MAX_HEADER_BYTES_TO_RETAIN);
        write_skill(
            tmp.path(),
            "alpha",
            &format!("---\nname: alpha\ndescription: {long}\n---\n"),
        );
        assert_eq!(
            source.list(&SkillFilter::default()).await.unwrap()[0].description,
            long
        );
        assert!(source.previous.read().unwrap()[0].is_none());
        write_skill(
            tmp.path(),
            "alpha",
            "---\nname: alpha\ndescription: short\n---\n",
        );
        let dirs = [tmp.path().join("alpha"), tmp.path().join("alpha")];
        for (start, count) in [(MAX_PARSED_HEADERS - 1, 1), (MAX_PARSED_HEADERS, 0)] {
            let listing = source.scan_directories(&dirs, start, 1, &read_skill);
            assert_eq!(listing.descriptors.len(), 2);
            assert_eq!(listing.headers.len(), count);
        }
    }

    #[tokio::test]
    async fn filtered_listing_does_not_retain_expanded_headers() {
        let tmp = tempfile::tempdir().unwrap();
        let source = FilesystemSkillSource::new(tmp.path(), SkillScope::Project);
        let value = "x".repeat(1024);
        let yaml =
            format!("name: alpha\ndescription: &d {value}\nmetadata:\n  a: *d\n  b: *d\n  c: *d\n");
        assert!(yaml.len() < MAX_HEADER_BYTES_TO_RETAIN);
        write_skill(tmp.path(), "alpha", &format!("---\n{yaml}---\n"));
        let filter = SkillFilter {
            query: Some("no match".into()),
            ..SkillFilter::default()
        };
        assert!(source.list(&filter).await.unwrap().is_empty());
        assert!(source.previous.read().unwrap()[0].is_none());
        let listed = source.list(&SkillFilter::default()).await.unwrap();
        assert_eq!(listed[0].description, value);
        assert_eq!(listed[0].metadata["c"], value);
        assert!(source.previous.read().unwrap()[0].is_none());
        let health = source.health_snapshot().await.unwrap();
        assert_eq!((health.invalid_count, health.total_count), (0, 1));
    }

    #[tokio::test]
    async fn retention_counts_capability_strings_and_collection_storage() {
        let tmp = tempfile::tempdir().unwrap();
        let source = FilesystemSkillSource::new(tmp.path(), SkillScope::Project);
        let value = "x".repeat(1024);
        let short = vec!["x"; 360].join(", ");
        for capabilities in [format!("&c {value}, *c, *c"), short] {
            let yaml = format!(
                "name: alpha\ndescription: skill\nrequires_capabilities: [{capabilities}]\n"
            );
            assert!(yaml.len() < MAX_HEADER_BYTES_TO_RETAIN);
            write_skill(tmp.path(), "alpha", &format!("---\n{yaml}---\n"));
            assert_eq!(source.list(&SkillFilter::default()).await.unwrap().len(), 1);
            assert!(source.previous.read().unwrap()[0].is_none());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cached_skill_still_needs_current_link_trust() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        std::fs::create_dir(&root).unwrap();
        write_skill(
            tmp.path(),
            "alpha",
            "---\nname: alpha\ndescription: linked\n---\n",
        );
        std::os::unix::fs::symlink(tmp.path().join("alpha"), root.join("alpha")).unwrap();
        let refused = Arc::new(AtomicBool::new(false));
        let check = Arc::clone(&refused);
        let source = FilesystemSkillSource::new(root, SkillScope::Project)
            .with_untrusted_targets(Arc::new(move |_, _| check.load(Ordering::Relaxed)));
        let filter = SkillFilter::default();
        let key = source.list(&filter).await.unwrap()[0].key.clone();
        refused.store(true, Ordering::Relaxed);
        assert!(source.list(&filter).await.unwrap().is_empty());
        assert_eq!(source.health_snapshot().await.unwrap().total_count, 0);
        assert!(matches!(
            source.load(&key).await,
            Err(SkillError::NotFound { .. })
        ));
        refused.store(false, Ordering::Relaxed);
        assert_eq!(source.list(&filter).await.unwrap().len(), 1);
    }

    #[test]
    fn partitioned_listing_retries_read_failures_in_order_on_the_caller() {
        use std::sync::Mutex;
        let tmp = tempfile::tempdir().unwrap();
        let source = FilesystemSkillSource::new(tmp.path(), SkillScope::Project);
        let dirs = ["alpha", "beta", "gamma", "missing"].map(|name| tmp.path().join(name));
        for name in ["alpha", "beta", "gamma"] {
            write_skill(
                tmp.path(),
                name,
                &format!("---\nname: {name}\ndescription: skill\n---\n"),
            );
        }
        let caller = std::thread::current().id();
        let attempts = Mutex::new([0; 4]);
        let retries = Mutex::new(Vec::new());
        let read = |dir: &Path| {
            let i = dirs.iter().position(|d| d == dir).unwrap();
            let mut counts = attempts.lock().unwrap();
            counts[i] += 1;
            if i != 1 && counts[i] == 1 {
                return Err(std::io::Error::other("too many open files"));
            }
            if counts[i] > 1 {
                assert_eq!(std::thread::current().id(), caller);
                assert!(counts.iter().all(|&n| n > 0));
                retries.lock().unwrap().push(i);
            }
            read_skill(dir)
        };
        let listing = source.scan_directories(&dirs, 0, 4, &read);
        assert_eq!(*retries.lock().unwrap(), [0, 2, 3]);
        assert_eq!((listing.invalid, listing.total), (1, 4));
        assert_eq!(
            listing
                .descriptors
                .iter()
                .map(|d| d.name.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "beta", "gamma"]
        );
        for (header, descriptor) in listing.headers.iter().zip(&listing.descriptors) {
            assert_eq!(header.as_ref().unwrap().descriptor.key, descriptor.key);
        }
        assert!(listing.headers[3].is_none());
    }

    #[tokio::test]
    async fn partitioned_listing_preserves_order_health_and_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let source = FilesystemSkillSource::new_with_identity(
            tmp.path().to_path_buf(),
            SkillScope::Project,
            SourceUuid::builtin(),
            SourceHealthThresholds::default(),
        );
        for i in 0..65 {
            let slug = format!("demo-{i}");
            write_skill(
                tmp.path(),
                &slug,
                &format!("---\nname: {slug}\ndescription: entry {i}\n---\nbody"),
            );
        }
        write_skill(
            tmp.path(),
            "nested/demo-2",
            "---\nname: demo-2\ndescription: nested\n---\nbody",
        );
        write_skill(tmp.path(), "broken", "missing header");
        write_skill(tmp.path(), "not a slug", "not a skill");
        let dirs = FilesystemSkillSource::discover_skill_directories(tmp.path());
        let serial = source.scan_directories(&dirs, 0, 1, &read_skill);
        assert_eq!((serial.invalid, serial.total), (2, 68));
        for workers in [2, 3, 4] {
            let parallel = source.scan_directories(&dirs, 0, workers, &read_skill);
            assert_eq!(
                serde_json::to_value(&parallel.descriptors).unwrap(),
                serde_json::to_value(&serial.descriptors).unwrap()
            );
            assert_eq!((parallel.invalid, parallel.total), (2, 68));
        }
        let filter = SkillFilter {
            query: Some("nested".into()),
            source_uuid: None,
        };
        assert_eq!(
            serde_json::to_value(source.list(&filter).await.unwrap()).unwrap(),
            serde_json::to_value(apply_filter(&serial.descriptors, &filter)).unwrap()
        );
        let health = source.health_snapshot().await.unwrap();
        assert_eq!((health.invalid_count, health.total_count), (2, 68));
        write_skill(
            tmp.path(),
            "broken",
            "---\nname: broken\ndescription: fixed\n---\nbody",
        );
        assert_eq!(
            source.list(&SkillFilter::default()).await.unwrap().len(),
            67
        );
        assert_eq!(source.health_snapshot().await.unwrap().invalid_count, 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn large_inventory_checks_links_on_the_callers_thread() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("skills");
        for i in 0..40 {
            let slug = format!("demo-{i}");
            write_skill(
                &root,
                &slug,
                &format!("---\nname: {slug}\ndescription: demo\n---\nbody"),
            );
        }
        write_skill(
            tmp.path(),
            "outside",
            "---\nname: outside\ndescription: hidden\n---\nbody",
        );
        std::os::unix::fs::symlink(tmp.path().join("outside"), root.join("outside")).unwrap();
        let caller = std::thread::current().id();
        let source = FilesystemSkillSource::new_with_identity(
            root,
            SkillScope::Project,
            SourceUuid::builtin(),
            SourceHealthThresholds::default(),
        )
        .with_untrusted_targets(Arc::new(move |_, _| {
            assert_eq!(std::thread::current().id(), caller);
            true
        }));
        let listed = source.list(&SkillFilter::default()).await.unwrap();
        assert_eq!(listed.len(), 40);
        assert!(
            !listed
                .iter()
                .any(|d| d.key.skill_name.as_str() == "outside")
        );
        let health = source.health_snapshot().await.unwrap();
        assert_eq!((health.invalid_count, health.total_count), (0, 40));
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

    /// The read of a resource trusts only the file it opened. Handed a name
    /// that is a link, a directory or a named pipe, it reads nothing: the
    /// link is not opened, and the other two are judged by what the opened
    /// file is.
    #[cfg(unix)]
    #[test]
    fn resource_read_opens_without_following_and_judges_the_opened_file() {
        let tmp = tempfile::tempdir().unwrap();
        let references = tmp.path().join("alpha").join(RESOURCE_DIRECTORY);
        std::fs::create_dir_all(&references).unwrap();
        std::fs::write(references.join("real.md"), "# Real\n").unwrap();
        std::os::unix::fs::symlink("real.md", references.join("link.md")).unwrap();
        std::fs::create_dir(references.join("directory.md")).unwrap();
        let key = SkillKey {
            source_uuid: SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap(),
            skill_name: SkillName::parse("alpha").unwrap(),
        };
        let directory = confined::ResourceDirectory::open(&key, tmp.path()).unwrap();
        let resource = |name: &str| SkillResource {
            name: name.to_string(),
            byte_length: 0,
        };
        let not_regular = |name: &str| {
            format!("resource 'references/{name}' of skill {key} is not a regular file")
        };

        // A regular file is read.
        assert_eq!(
            directory.read(&key, &resource("real.md")).unwrap(),
            "# Real\n"
        );

        // A link is not opened, although it leads to that regular file.
        let refused = directory.read(&key, &resource("link.md")).unwrap_err();
        let unopened = format!("read resource 'references/link.md' of skill {key}: ");
        assert!(
            matches!(&refused, SkillError::Load(message) if message.starts_with(&unopened)),
            "{refused:?}"
        );

        // A directory opens; the opened file says it is no regular file.
        let refused = directory.read(&key, &resource("directory.md")).unwrap_err();
        assert!(
            matches!(&refused, SkillError::Load(message) if **message == not_regular("directory.md")),
            "{refused:?}"
        );

        // So does a named pipe, and the open does not wait for a writer.
        #[cfg(target_os = "linux")]
        {
            rustix::fs::mknodat(
                rustix::fs::CWD,
                references.join("pipe.md"),
                rustix::fs::FileType::Fifo,
                rustix::fs::Mode::from_raw_mode(0o600),
                0,
            )
            .unwrap();
            let refused = directory.read(&key, &resource("pipe.md")).unwrap_err();
            assert!(
                matches!(&refused, SkillError::Load(message) if **message == not_regular("pipe.md")),
                "{refused:?}"
            );
        }
    }
}
