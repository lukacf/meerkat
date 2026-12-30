//! Scoped, restartable byte transfers. The application supplies the realm and
//! authenticated principal. Only the enclosing file service can open bytes.
//!
//! One SQLite transaction commits an owner's snapshot and the chunks it
//! admits or releases. Publication changes only the snapshot. No bytes are
//! copied to the image store and no address here can open a legacy blob.
//! A verifier can die after freezing an attempt: the exact same finalize
//! command re-reads the frozen chunks with bounded memory.

use std::{
    num::NonZeroU64,
    path::{Path, PathBuf},
};

use meerkat_core::{
    artifact::{ArtifactId, FileRevision},
    auth::PrincipalRef,
    connection::RealmId,
};
use rusqlite::{Connection, Transaction};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::lifecycle::{UploadEvent, UploadPhase, advance};

mod db;
mod policy;
#[cfg(test)]
mod tests;
pub(crate) use policy::digest_valid;
use policy::{Finalization, Transfer};

/// A single wire spelling identifies an operation across upload, result,
/// share and order replay.
pub(crate) fn operation(key: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(key).map_err(|_| StorageError::InvalidRequest)?;
    if id.get_variant() != uuid::Variant::RFC4122
        || id.get_version_num() != 4
        || id.to_string() != key
    {
        return Err(StorageError::InvalidRequest);
    }
    Ok(id)
}

pub(crate) const MAX_CHUNK: u64 = 256 * 1024;
const MAX_WIRE_INT: u64 = (1 << 53) - 1;
const STAGING_TTL_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FileLimits {
    pub max_chunk_bytes: u64,
    pub max_file_bytes: u64,
    pub max_owner_bytes: u64,
    pub max_total_bytes: u64,
}

impl Default for FileLimits {
    fn default() -> Self {
        Self {
            max_chunk_bytes: MAX_CHUNK,
            max_file_bytes: 256 << 20,
            max_owner_bytes: 1 << 30,
            max_total_bytes: 8 << 30,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FileUsage {
    pub logical_bytes: u64,
    pub physical_bytes: u64,
    pub pending_bytes: u64,
    pub reclaimable_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Upload {
    pub upload_id: String,
    pub attempt: u64,
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ResultProvenance {
    pub request_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_order_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UploadIntent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ResultProvenance>,
    pub operation_id: String,
    pub filename: String,
    pub media_type: String,
    pub size_bytes: u64,
    pub expected_head: Option<FileRevision>,
    pub detected_media_type: Option<String>,
    pub expires_at_ms: Option<u64>,
    pub sources: Vec<FileRevision>,
    pub origin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredVersion {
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UploadStatus {
    Uploading { upload: Upload },
    Verifying,
    Committed { version: StoredVersion },
    Cancelled,
    Expired,
}

/// Stable refusals. Storage details, identifiers and content are never part
/// of the messages returned through the file service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StorageError {
    #[error("invalid file transfer request")]
    InvalidRequest,
    #[error("range is empty, too large or outside the file")]
    InvalidRange,
    #[error("file or transfer unavailable")]
    NotFound,
    #[error("operation, attempt, offset or revision conflicts with current state")]
    Conflict,
    #[error("file or transfer expired")]
    Expired,
    #[error("file or chunk exceeds the permitted size")]
    TooLarge,
    #[error("owner file quota exceeded")]
    OwnerQuota,
    #[error("aggregate file quota exceeded")]
    TotalQuota,
    #[error("file length or digest does not match")]
    Integrity,
    #[error("file storage unavailable")]
    Unavailable,
}

type Result<T> = std::result::Result<T, StorageError>;

/// Non-serializable proof held between expensive hashing and the final
/// authorization check. No authority to publish follows from holding it.
pub(crate) struct VerifiedUpload {
    realm: RealmId,
    path: PathBuf,
    owner: PrincipalRef,
    upload: Upload,
    sha256: String,
    observation: Option<policy::Observation>,
}

#[derive(Debug, Clone)]
pub(crate) struct FileStore {
    path: PathBuf,
    realm: RealmId,
    limits: FileLimits,
    #[cfg(test)]
    read_bytes: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl FileStore {
    pub(crate) fn open(path: &Path, realm: RealmId, limits: FileLimits) -> Result<Self> {
        limits.validate()?;
        let store = Self {
            path: path.to_owned(),
            realm,
            limits,
            #[cfg(test)]
            read_bytes: std::sync::Arc::default(),
        };
        store.connection(|_| Ok(()))?;
        Ok(store)
    }

    #[cfg(test)]
    pub(crate) fn read_bytes(&self) -> u64 {
        self.read_bytes.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn limits(&self) -> FileLimits {
        self.limits
    }

    pub(crate) fn begin(
        &self,
        owner: &PrincipalRef,
        intent: &UploadIntent,
        now_ms: u64,
    ) -> Result<Upload> {
        intent.validate(owner, &self.realm)?;
        self.write(|tx| {
            if let Some(existing) = self.operation(tx, owner, &intent.operation_id)? {
                return existing.replay_begin(intent);
            }
            self.expire_in(tx, now_ms)?;
            let current = self.current_head(tx, intent.expected_head.as_ref())?;
            policy::check_head(owner, intent, current.as_ref(), now_ms)?;
            let reserved = self.reservations(tx, owner)?;
            let transfer = Transfer::reserve(owner, intent, now_ms, self.limits, reserved)?;
            self.save(tx, &transfer)?;
            Ok(transfer.upload)
        })
    }

    pub(crate) fn by_operation(
        &self,
        owner: &PrincipalRef,
        operation_id: &str,
        now_ms: u64,
    ) -> Result<Option<(UploadIntent, UploadStatus)>> {
        self.connection(|conn| {
            self.operation(conn, owner, operation_id)?
                .map(|s| {
                    let status = s.status(now_ms)?;
                    Ok((s.intent, status))
                })
                .transpose()
        })
    }

    pub(crate) fn intent(&self, owner: &PrincipalRef, upload_id: &str) -> Result<UploadIntent> {
        self.connection(|conn| Ok(self.load(conn, owner, upload_id)?.intent))
    }

    pub(crate) fn status(
        &self,
        owner: &PrincipalRef,
        upload_id: &str,
        now_ms: u64,
    ) -> Result<UploadStatus> {
        self.connection(|conn| self.load(conn, owner, upload_id)?.status(now_ms))
    }

    pub(crate) fn restart(
        &self,
        owner: &PrincipalRef,
        upload_id: &str,
        attempt: u64,
        now_ms: u64,
    ) -> Result<Upload> {
        self.write(|tx| {
            let mut record = self.load(tx, owner, upload_id)?;
            record.restart(attempt, now_ms)?;
            self.discard_chunks(tx, &record)?;
            self.save(tx, &record)?;
            Ok(record.upload)
        })
    }

    pub(crate) fn cancel(
        &self,
        owner: &PrincipalRef,
        upload_id: &str,
        attempt: u64,
        now_ms: u64,
    ) -> Result<()> {
        self.write(|tx| {
            let mut record = self.load(tx, owner, upload_id)?;
            record.cancel(attempt, now_ms)?;
            self.discard_chunks(tx, &record)?;
            self.save(tx, &record)
        })
    }

    pub(crate) fn append(
        &self,
        owner: &PrincipalRef,
        upload_id: &str,
        attempt: u64,
        offset: u64,
        bytes: &[u8],
        now_ms: u64,
    ) -> Result<Upload> {
        self.write(|tx| {
            let mut record = self.load(tx, owner, upload_id)?;
            record.append(attempt, offset, bytes.len(), self.limits, now_ms)?;
            db::insert_chunk(tx, upload_id, offset, bytes)?;
            self.save(tx, &record)?;
            Ok(record.upload)
        })
    }

    pub(crate) fn finalize(
        &self,
        owner: &PrincipalRef,
        upload_id: &str,
        attempt: u64,
        size_bytes: u64,
        sha256: &str,
        now_ms: u64,
    ) -> Result<StoredVersion> {
        let started = std::time::Instant::now();
        let request = Finalization {
            attempt,
            size_bytes,
            sha256,
        };
        let frozen = self.freeze(owner, upload_id, request, now_ms)?;
        if let Some(version) = frozen {
            return Ok(version);
        }
        let observed = self.observe_bytes(owner, upload_id, request, now_ms)?;
        // Hashing a large upload may cross a deadline. Observe elapsed time
        // against the caller's clock before accepting a publication.
        let elapsed_ms =
            u64::try_from(started.elapsed().as_millis()).map_err(|_| StorageError::Unavailable)?;
        let at = now_ms
            .checked_add(elapsed_ms)
            .filter(|n| *n <= MAX_WIRE_INT)
            .ok_or(StorageError::InvalidRequest)?;
        self.publish(owner, upload_id, request, &observed, at)
    }

    /// Keep hashing outside the work owner's custody. Before presenting a
    /// host result the caller checks its bound request digest. Direct derived
    /// uploads instead bind their digest on the first verification request.
    pub(crate) fn verify_result_bytes(
        &self,
        owner: &PrincipalRef,
        upload: &Upload,
        size: u64,
        sha256: &str,
        now_ms: u64,
    ) -> Result<VerifiedUpload> {
        if upload.offset != size {
            return Err(StorageError::Integrity);
        }
        if !digest_valid(sha256) {
            return Err(StorageError::InvalidRequest);
        }
        if self.intent(owner, &upload.upload_id)?.sources.is_empty() {
            return Err(StorageError::NotFound);
        }
        let request = Finalization {
            attempt: upload.attempt,
            size_bytes: size,
            sha256,
        };
        let observation = match self.freeze(owner, &upload.upload_id, request, now_ms)? {
            Some(_) => None,
            None => Some(self.observe_bytes(owner, &upload.upload_id, request, now_ms)?),
        };
        Ok(VerifiedUpload {
            realm: self.realm.clone(),
            path: self.path.clone(),
            owner: owner.clone(),
            upload: upload.clone(),
            sha256: sha256.into(),
            observation,
        })
    }

    /// Called under renewed result authority. Re-read the exact operation
    /// in the publication transaction, including for an already-saved reply.
    pub(crate) fn publish_result(
        &self,
        owner: &PrincipalRef,
        verified: VerifiedUpload,
        now_ms: u64,
    ) -> Result<StoredVersion> {
        if verified.owner != *owner || verified.realm != self.realm || verified.path != self.path {
            return Err(StorageError::NotFound);
        }
        let request = Finalization {
            attempt: verified.upload.attempt,
            size_bytes: verified.upload.offset,
            sha256: &verified.sha256,
        };
        let upload_id = &verified.upload.upload_id;
        match verified.observation {
            Some(observed) => self.publish(owner, upload_id, request, &observed, now_ms),
            None => self.connection(|conn| {
                self.load(conn, owner, upload_id)?
                    .verify(request, now_ms)?
                    .ok_or(StorageError::Conflict)
            }),
        }
    }

    fn freeze(
        &self,
        owner: &PrincipalRef,
        upload_id: &str,
        request: Finalization<'_>,
        now_ms: u64,
    ) -> Result<Option<StoredVersion>> {
        self.write(|tx| {
            let mut record = self.load(tx, owner, upload_id)?;
            let replay = record.verify(request, now_ms)?;
            if replay.is_none() {
                self.save(tx, &record)?;
            }
            Ok(replay)
        })
    }

    fn publish(
        &self,
        owner: &PrincipalRef,
        upload_id: &str,
        request: Finalization<'_>,
        observed: &policy::Observation,
        now_ms: u64,
    ) -> Result<StoredVersion> {
        // A failed proof must *commit* its rejection and release capacity.
        // Infrastructure errors leave the frozen operation recoverable.
        self.write(|tx| {
            let mut record = self.load(tx, owner, upload_id)?;
            if let Some(replay) = record.verify(request, now_ms)? {
                return Ok(Ok(replay));
            }
            let current = self.current_head(tx, record.intent.expected_head.as_ref())?;
            let sources = self.source_presence(tx, &record.intent.sources, now_ms)?;
            let result = record.finish(&self.realm, current.as_ref(), observed, sources, now_ms)?;
            if result.is_err() {
                self.discard_chunks(tx, &record)?;
            }
            self.save(tx, &record)?;
            if let Ok(version) = &result {
                db::index_sources(tx, version)?;
            }
            Ok(result)
        })?
    }

    pub(crate) fn stat(&self, file: &FileRevision, now_ms: u64) -> Result<StoredVersion> {
        self.connection(|conn| self.lookup(conn, file)?.visible(now_ms))
    }

    pub(crate) fn result_order_id(
        &self,
        file: &FileRevision,
        now_ms: u64,
    ) -> Result<Option<String>> {
        Ok(self
            .result_provenance(file, now_ms)?
            .and_then(|p| p.work_order_id))
    }

    pub(crate) fn result_provenance(
        &self,
        file: &FileRevision,
        now_ms: u64,
    ) -> Result<Option<ResultProvenance>> {
        self.connection(|conn| {
            let record = self.lookup(conn, file)?;
            record.visible(now_ms)?;
            Ok(record.intent.result)
        })
    }

    pub(crate) fn delete(&self, file: &FileRevision, now_ms: u64) -> Result<()> {
        self.write(|tx| {
            let mut record = self.lookup(tx, file)?;
            record.delete(now_ms)?;
            self.discard_chunks(tx, &record)?;
            self.save(tx, &record)
        })
    }

    pub(crate) fn expire(&self, now_ms: u64) -> Result<usize> {
        self.write(|tx| self.expire_in(tx, now_ms))
    }
}
