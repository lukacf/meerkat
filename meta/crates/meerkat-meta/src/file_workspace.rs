//! Explicitly move bytes between the file authority and an existing private
//! tool workspace. This adapter never runs a command or chooses a tool.
//!
//! A host with an isolated volume for an agent can map its authenticated
//! principal to that volume in the launch's protected file-workspaces.json.
//! There is no project, home or shared temporary directory fallback.
//! A checkout is a delivered copy. The host owns its isolation and cleanup.
//! In particular, Unix permissions do not isolate processes sharing a uid.

use super::file_host::FileHost;
use meerkat_core::{PrincipalRef, artifact::FileRevision};
use meerkat_files::{FileError, FileService, access::FileWork};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Checkout {
    pub file: FileRevision,
    pub operation_id: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RegisterResult {
    pub file: FileRevision,
    pub operation_id: String,
    pub checkout_id: String,
    /// A regular file in the checkout’s output_dir. Only one filename.
    pub filename: String,
    pub media_type: String,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod tool_root;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod local {
    use super::tool_root::ToolRoot;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    use super::unix as platform;
    #[cfg(windows)]
    use super::windows as platform;
    use super::*;
    use meerkat_core::artifact::FileRight;
    use meerkat_files::{FileCommand, FileReply, FileResultRequest, FileVersion, operation};
    use platform::Directory;
    use serde::Serialize;
    use sha2::{Digest, Sha256};
    use std::{
        fs::File,
        io::{Read, Seek, Write},
        path::{Component, Path, PathBuf},
    };

    const POLICY_LIMIT: u64 = 1 << 20;

    #[derive(Deserialize, PartialEq, Eq)]
    #[serde(deny_unknown_fields)]
    struct Binding {
        principal: PrincipalRef,
        host_root: PathBuf,
        tool_root: Option<ToolRoot>,
    }

    fn absolute(path: &Path) -> bool {
        path.is_absolute() && !path.components().any(|p| p == Component::ParentDir)
    }

    impl Binding {
        fn load(policy: &Path, actor: &PrincipalRef) -> Result<Self, FileError> {
            let file = platform::open_policy(policy)?;
            let mut data = Vec::new();
            file.take(POLICY_LIMIT + 1)
                .read_to_end(&mut data)
                .map_err(|_| FileError::Unavailable)?;
            if data.len() as u64 > POLICY_LIMIT {
                return Err(FileError::Unavailable);
            }
            let mut rows: Vec<Self> =
                serde_json::from_slice(&data).map_err(|_| FileError::Unavailable)?;
            let pos = rows
                .iter()
                .position(|r| &r.principal == actor)
                .ok_or(FileError::Denied)?;
            let row = rows.swap_remove(pos);
            let state = policy
                .parent()
                .ok_or(FileError::Unavailable)?
                .canonicalize()
                .map_err(|_| FileError::Unavailable)?;
            if let Some(tool_root) = &row.tool_root {
                tool_root.validate()?;
            }
            if !absolute(&row.host_root) || platform::overlaps(&row.host_root, &state)? {
                return Err(FileError::Denied);
            }
            for other in rows {
                if &other.principal == actor
                    || !absolute(&other.host_root)
                    || platform::overlaps(&row.host_root, &other.host_root)?
                {
                    return Err(FileError::Denied);
                }
            }
            Ok(row)
        }
    }

    // Keep a portable suffix for existing tools without interpreting it.
    // The untrusted display name must not become a command, special path,
    // configuration file or project instructions on the tool's machine.
    fn input_name(version: &FileVersion) -> String {
        match version.filename.rsplit_once('.') {
            Some((_, suffix))
                if (1..=32).contains(&suffix.len())
                    && suffix.bytes().all(|b| b.is_ascii_alphanumeric()) =>
            {
                format!("input.{suffix}")
            }
            _ => "input".to_owned(),
        }
    }

    struct WorkspaceCopy {
        binding: Binding,
        root: Directory,
        folder: String,
        input: String,
    }

    impl WorkspaceCopy {
        fn open(
            policy: &Path,
            actor: &PrincipalRef,
            file: &FileRevision,
            work: Option<&FileWork<'_>>,
            id: &str,
        ) -> Result<Self, FileError> {
            let id = operation(id)?;
            let binding = Binding::load(policy, actor)?;
            let root = Directory::root(&binding.host_root)?;
            let context = serde_json::to_vec(&(actor, file, work.map(|w| w.order_id)))
                .map_err(|_| FileError::Unavailable)?;
            Ok(Self {
                binding,
                root,
                folder: format!("checkout-{id}"),
                input: format!("input-{:x}", Sha256::digest(context)),
            })
        }

        fn check_input(&self, dir: &Directory, version: &FileVersion) -> Result<(), FileError> {
            let input_dir = dir.child(&self.input)?.ok_or(FileError::Conflict)?;
            let mut f = input_dir.read(&input_name(version)).map_err(|e| {
                if e == FileError::NotFound {
                    FileError::Conflict
                } else {
                    e
                }
            })?;
            if f.metadata().map_err(|_| FileError::Unavailable)?.len() != version.size_bytes
                || digest(&mut f, version.size_bytes)? != version.sha256
            {
                return Err(FileError::Conflict);
            }
            Ok(())
        }

        fn publish(&self, source: &Source<'_, '_>, version: &FileVersion) -> Result<(), FileError> {
            if let Some(dir) = self.root.child(&self.folder)? {
                return self.check_input(&dir, version);
            }
            let filename = input_name(version);
            let mut stage = self.root.stage(&self.input, &filename)?;
            source.copy_to(stage.writer(), version)?;
            stage.sync()?;
            let result = source.service.with_consistent_access(|| {
                source.authorize(FileRight::Read)?;
                self.revalidate(source)?;
                stage.publish(&self.folder)
            });
            if result == Err(FileError::Conflict) {
                // A racing identical checkout can have won publication.
                let dir = self.root.child(&self.folder)?.ok_or(FileError::Conflict)?;
                return self.check_input(&dir, version);
            }
            result
        }

        fn revalidate(&self, source: &Source<'_, '_>) -> Result<(), FileError> {
            let live = Binding::load(source.policy, source.actor)?;
            if live != self.binding || !self.root.same(&Directory::root(&live.host_root)?)? {
                return Err(FileError::Denied);
            }
            Ok(())
        }
    }

    fn digest(file: &mut File, len: u64) -> Result<String, FileError> {
        let mut hash = Sha256::new();
        let count = std::io::copy(&mut file.take(len.saturating_add(1)), &mut hash)
            .map_err(|_| FileError::Unavailable)?;
        if count != len {
            return Err(FileError::Integrity);
        }
        Ok(format!("{:x}", hash.finalize()))
    }

    struct Source<'a, 'w> {
        service: &'a FileService,
        actor: &'a PrincipalRef,
        work: Option<&'a FileWork<'w>>,
        file: &'a FileRevision,
        policy: &'a Path,
    }

    impl Source<'_, '_> {
        fn metadata(&self) -> Result<FileVersion, FileError> {
            match self.work {
                Some(work) => match self.service.command_with_work(
                    self.actor,
                    FileCommand::Stat {
                        file: self.file.clone(),
                    },
                    work,
                )? {
                    FileReply::Version(record) => Ok(*record),
                    _ => Err(FileError::Unavailable),
                },
                None => self.service.metadata(self.actor, self.file),
            }
        }

        fn authorize(&self, right: FileRight) -> Result<(), FileError> {
            match self.work {
                Some(work) => self.service.authorize_for_work(self.file, right, work),
                None => self.service.authorize(self.actor, self.file, right),
            }
        }

        fn copy_to(&self, writer: &mut File, version: &FileVersion) -> Result<(), FileError> {
            let mut offset = 0;
            let mut hash = Sha256::new();
            while offset < version.size_bytes {
                let length = self
                    .service
                    .limits()
                    .max_chunk_bytes
                    .min(version.size_bytes - offset);
                let bytes = match self.work {
                    Some(work) => self
                        .service
                        .read_range_for_work(work, self.file, offset, length)?,
                    None => self
                        .service
                        .read_range(self.actor, self.file, offset, length)?,
                };
                if bytes.len() as u64 != length || length == 0 {
                    return Err(FileError::Integrity);
                }
                hash.update(&bytes);
                writer
                    .write_all(&bytes)
                    .map_err(|_| FileError::Unavailable)?;
                offset += length;
            }
            if format!("{:x}", hash.finalize()) != version.sha256 {
                return Err(FileError::Integrity);
            }
            Ok(())
        }
    }

    #[derive(Serialize)]
    struct CheckoutReceipt {
        path: String,
        output_dir: String,
        checkout_id: String,
        size_bytes: u64,
        sha256: String,
        file: FileRevision,
    }

    impl Checkout {
        pub(crate) fn execute(
            self,
            service: &FileService,
            actor: &PrincipalRef,
            work: Option<&FileWork<'_>>,
            host: &FileHost,
        ) -> Result<Value, FileError> {
            self.execute_at(service, actor, work, host.workspace_policy())
        }

        pub(super) fn execute_at(
            self,
            service: &FileService,
            actor: &PrincipalRef,
            work: Option<&FileWork<'_>>,
            policy: &Path,
        ) -> Result<Value, FileError> {
            let source = Source {
                service,
                actor,
                work,
                file: &self.file,
                policy,
            };
            let copy =
                WorkspaceCopy::open(source.policy, actor, &self.file, work, &self.operation_id)?;
            let version = source.metadata()?;
            copy.publish(&source, &version)?;
            copy.revalidate(&source)?;
            source.authorize(FileRight::Read)?;
            let root = copy
                .binding
                .tool_root
                .unwrap_or(ToolRoot::Native(copy.binding.host_root));
            let (output_dir, path) = root.project(&copy.folder, &copy.input, &input_name(&version));
            serde_json::to_value(CheckoutReceipt {
                path,
                output_dir,
                checkout_id: self.operation_id,
                size_bytes: version.size_bytes,
                sha256: version.sha256,
                file: self.file,
            })
            .map_err(|_| FileError::Unavailable)
        }
    }

    impl RegisterResult {
        pub(crate) fn execute(
            self,
            service: &FileService,
            actor: &PrincipalRef,
            work: Option<&FileWork<'_>>,
            host: &FileHost,
        ) -> Result<Value, FileError> {
            self.execute_at(service, actor, work, host.workspace_policy())
        }

        pub(super) fn execute_at(
            self,
            service: &FileService,
            actor: &PrincipalRef,
            work: Option<&FileWork<'_>>,
            policy: &Path,
        ) -> Result<Value, FileError> {
            operation(&self.operation_id)?;
            if self.filename.trim().is_empty()
                || self.filename.len() > 255
                || self.filename.chars().any(char::is_control)
                || self.filename.contains(['/', '\\', '\0'])
                || matches!(self.filename.as_str(), "." | "..")
            {
                return Err(FileError::InvalidRequest);
            }
            let source = Source {
                service,
                actor,
                work,
                file: &self.file,
                policy,
            };
            let copy =
                WorkspaceCopy::open(source.policy, actor, &self.file, work, &self.checkout_id)?;
            if self.filename == copy.input {
                return Err(FileError::InvalidRequest);
            }
            let version = source.metadata()?;
            source.authorize(FileRight::Derive)?;
            let dir = copy.root.child(&copy.folder)?.ok_or(FileError::NotFound)?;
            copy.check_input(&dir, &version)?;
            let mut file = dir.read(&self.filename)?;
            let size_bytes = file.metadata().map_err(|_| FileError::Unavailable)?.len();
            if size_bytes > service.limits().max_file_bytes {
                return Err(FileError::TooLarge);
            }
            let sha256 = digest(&mut file, size_bytes)?;
            file.rewind().map_err(|_| FileError::Unavailable)?;
            copy.revalidate(&source)?;
            let request = FileResultRequest {
                file: self.file,
                operation_id: self.operation_id,
                filename: self.filename,
                media_type: self.media_type,
                size_bytes,
                sha256,
            };
            serde_json::to_value(service.register_result(actor, work, request, file)?)
                .map_err(|_| FileError::Unavailable)
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod unsupported {
    use super::*;
    impl Checkout {
        pub(crate) fn execute(
            self,
            _: &FileService,
            _: &PrincipalRef,
            _: Option<&FileWork<'_>>,
            _: &FileHost,
        ) -> Result<Value, FileError> {
            let Self {
                file: _,
                operation_id: _,
            } = self;
            Err(FileError::Unsupported)
        }
    }
    impl RegisterResult {
        pub(crate) fn execute(
            self,
            _: &FileService,
            _: &PrincipalRef,
            _: Option<&FileWork<'_>>,
            _: &FileHost,
        ) -> Result<Value, FileError> {
            let Self {
                file: _,
                operation_id: _,
                checkout_id: _,
                filename: _,
                media_type: _,
            } = self;
            Err(FileError::Unsupported)
        }
    }
}

#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod tests;
