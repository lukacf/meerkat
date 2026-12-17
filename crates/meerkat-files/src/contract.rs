//! The common command and receipt vocabulary for authenticated file surfaces.
//! Neither the current actor nor a storage address is a client-controlled field.
use crate::{
    access::{AccessError, Grant},
    storage::{FileLimits, FileUsage, StorageError, Upload},
};
use meerkat_core::{
    artifact::{FileRevision, FileRight},
    auth::PrincipalRef,
};
use serde::{Deserialize, Serialize};

/// Stable service errors. No adapter or storage diagnostics are public.
macro_rules! file_errors {
    ($($kind:ident => ($code:literal,$message:literal)),+ $(,)?) => {
        #[derive(Debug,Clone,Copy,PartialEq,Eq,thiserror::Error)]
        pub enum FileError {
            $(#[error($message)] $kind,)+
        }
        impl FileError {
            pub const CODES:&'static [&'static str]=&[$($code,)+];
            pub const fn code(&self)->&'static str {
                match self { $(Self::$kind => $code,)+ }
            }
        }
    }
}
file_errors! {
    InvalidRequest => ("invalid_request","Invalid file operation"),
    InvalidRange => ("invalid_range","Range is empty, too large or outside the file"),
    NotFound => ("not_found","File or upload unavailable"),
    Conflict => ("conflict","Operation, revision or offset conflicts with current state"),
    Expired => ("expired","Upload has expired"),
    TooLarge => ("too_large","File or chunk exceeds the configured limit"),
    OwnerQuota => ("owner_quota","File owner quota exceeded"),
    TotalQuota => ("total_quota","Storage quota exceeded"),
    Integrity => ("integrity","Content length or digest mismatch"),
    Unavailable => ("unavailable","File service unavailable"),
    Denied => ("denied","File operation not permitted"),
    Unsupported => ("unsupported","Requested file capability is unavailable")
}

impl From<StorageError> for FileError {
    fn from(e: StorageError) -> Self {
        match e {
            StorageError::InvalidRequest => Self::InvalidRequest,
            StorageError::InvalidRange => Self::InvalidRange,
            StorageError::NotFound => Self::NotFound,
            StorageError::Conflict => Self::Conflict,
            StorageError::Expired => Self::Expired,
            StorageError::TooLarge => Self::TooLarge,
            StorageError::OwnerQuota => Self::OwnerQuota,
            StorageError::TotalQuota => Self::TotalQuota,
            StorageError::Integrity => Self::Integrity,
            StorageError::Unavailable => Self::Unavailable,
        }
    }
}
impl From<AccessError> for FileError {
    fn from(e: AccessError) -> Self {
        match e {
            AccessError::Invalid => Self::InvalidRequest,
            AccessError::Conflict => Self::Conflict,
            AccessError::Denied => Self::Denied,
            AccessError::Unavailable => Self::Unavailable,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileRange {
    pub file: FileRevision,
    pub offset: u64,
    pub length: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FileCommand {
    Limits {},
    Begin {
        operation_id: String,
        filename: String,
        media_type: String,
        size_bytes: u64,
        expected_head: Option<FileRevision>,
        expires_at_ms: Option<u64>,
    },
    BeginResult {
        operation_id: String,
        filename: String,
        media_type: String,
        size_bytes: u64,
        sources: Vec<FileRevision>,
        expires_at_ms: Option<u64>,
    },
    Restart {
        upload_id: String,
        attempt: u64,
    },
    Cancel {
        upload_id: String,
        attempt: u64,
    },
    Status {
        upload_id: String,
    },
    Finalize {
        upload_id: String,
        attempt: u64,
        size_bytes: u64,
        sha256: String,
    },
    List {
        after: Option<FileRevision>,
        limit: Option<usize>,
    },
    Versions {
        file: FileRevision,
        after: Option<FileRevision>,
        limit: Option<usize>,
    },
    Stat {
        file: FileRevision,
    },
    Share {
        file: FileRevision,
        grantee: PrincipalRef,
        rights: Vec<FileRight>,
        expires_at_ms: u64,
        operation_id: String,
    },
    Grants {
        file: FileRevision,
    },
    Revoke {
        file: FileRevision,
        grant_id: String,
    },
    Delete {
        file: FileRevision,
    },
    Usage {},
}

impl FileCommand {
    pub fn is_mutating(&self) -> bool {
        match self {
            Self::Limits {}
            | Self::Status { .. }
            | Self::List { .. }
            | Self::Versions { .. }
            | Self::Stat { .. }
            | Self::Grants { .. }
            | Self::Usage {} => false,
            Self::Begin { .. }
            | Self::BeginResult { .. }
            | Self::Restart { .. }
            | Self::Cancel { .. }
            | Self::Finalize { .. }
            | Self::Share { .. }
            | Self::Revoke { .. }
            | Self::Delete { .. } => true,
        }
    }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FileVersion {
    pub file: FileRevision,
    pub filename: String,
    pub media_type: String,
    pub detected_media_type: Option<String>,
    pub size_bytes: u64,
    pub sha256: String,
    pub owner: PrincipalRef,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub sources: Vec<FileRevision>,
    pub origin: String,
    pub rights: Vec<FileRight>,
    pub can_delete: bool,
    pub can_manage_grants: bool,
    pub can_create_version: bool,
    pub access_expires_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_order_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub derived: Option<Vec<FileRevision>>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FileStatus {
    Uploading { upload: Upload },
    Cancelled,
    Expired,
    Verifying,
    Committed { version: Box<FileVersion> },
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum FileReply {
    Limits(FileLimits),
    Upload(Upload),
    Status(FileStatus),
    Cancelled {
        cancelled: bool,
    },
    Version(Box<FileVersion>),
    Page {
        files: Vec<FileVersion>,
        next_cursor: Option<FileRevision>,
    },
    Grant(Grant),
    Grants {
        grants: Vec<Grant>,
    },
    Revoked {
        revoked: bool,
    },
    Deleted {
        deleted: bool,
    },
    Usage(FileUsage),
    WorkResult {
        file: FileRevision,
        #[schemars(with = "String")]
        operation_id: uuid::Uuid,
        order_id: String,
    },
}

/// The recipient is resolved from the immutable source under custody.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileReturnToSource {
    pub file: FileRevision,
    pub expires_at_ms: u64,
    pub operation_id: String,
}

/// Authenticated host message. File references never grant access.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileMessage {
    pub member: String,
    pub expected_member: Option<PrincipalRef>,
    pub message: String,
    pub files: Vec<FileRevision>,
    pub operation_id: String,
}

/// Register an output from an existing host tool. A direct operation has
/// one source. For an order, `file` identifies one of the required inputs
/// and the entire accepted set governs the result. No path or bytes cross here.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileResultRequest {
    pub file: FileRevision,
    pub operation_id: String,
    pub filename: String,
    pub media_type: String,
    pub size_bytes: u64,
    pub sha256: String,
}
