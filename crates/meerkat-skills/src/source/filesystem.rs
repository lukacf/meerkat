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

use crate::parser::parse_skill_md;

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
