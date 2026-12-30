//! Diagnostic observations only. The grant owner never consumes this stream.
//! Hash complete qualified identities and pins before crossing the sink boundary.
use crate::{FileCommand, FileError, FileReply, FileService, PrincipalRef, now_ms};
use meerkat_core::artifact::FileRevision;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAccessObservation {
    pub subject: Option<String>,
    pub revision: Option<String>,
    pub operation: &'static str,
    pub decision: &'static str,
    pub at_ms: Option<u64>,
}

pub(crate) type Observer = Box<dyn Fn(&FileAccessObservation) + Send + Sync>;

fn coordinate(value: &impl serde::Serialize) -> Option<String> {
    let bytes = serde_json::to_vec(value).ok()?;
    Some(format!("{:x}", Sha256::digest(bytes)))
}

impl FileService {
    /// Install the host's content-free audit sink. The sink may be called
    /// under custody and must not block, re-enter or authorize operations.
    pub fn with_access_observer(
        mut self,
        observe: impl Fn(&FileAccessObservation) + Send + Sync + 'static,
    ) -> Self {
        self.observer = Some(Box::new(observe));
        self
    }

    pub(crate) fn observed<T>(
        &self,
        actor: &PrincipalRef,
        file: Option<&FileRevision>,
        operation: &'static str,
        result: Result<T, FileError>,
    ) -> Result<T, FileError> {
        if let Some(sink) = &self.observer {
            sink(&FileAccessObservation {
                subject: coordinate(actor),
                revision: file.and_then(coordinate),
                operation,
                decision: result.as_ref().err().map_or("allowed", FileError::code),
                at_ms: now_ms().ok(),
            });
        }
        result
    }

    pub fn command(
        &self,
        actor: &PrincipalRef,
        command: FileCommand,
    ) -> Result<FileReply, FileError> {
        use FileCommand as C;
        let (op, target) = match &command {
            C::Limits {} => ("limits", None),
            C::Begin { expected_head, .. } => ("begin", expected_head.clone()),
            C::BeginResult { .. } => ("begin_result", None),
            C::Restart { .. } => ("restart", None),
            C::Cancel { .. } => ("cancel", None),
            C::Status { .. } => ("status", None),
            C::Finalize { .. } => ("finalize", None),
            C::List { .. } => ("list", None),
            C::Versions { file, .. } => ("versions", Some(file.clone())),
            C::Stat { file } => ("stat", Some(file.clone())),
            C::Share { file, .. } => ("share", Some(file.clone())),
            C::Grants { file } => ("grants", Some(file.clone())),
            C::Revoke { file, .. } => ("revoke", Some(file.clone())),
            C::Delete { file } => ("delete", Some(file.clone())),
            C::Usage {} => ("usage", None),
        };
        let result = self.execute(actor, command);
        let pin = match &result {
            Ok(FileReply::Version(version)) => Some(version.file.clone()),
            Ok(FileReply::Status(crate::FileStatus::Committed { version })) => {
                Some(version.file.clone())
            }
            _ => target,
        };
        self.observed(actor, pin.as_ref(), op, result)
    }
}
