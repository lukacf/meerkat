//! Upload authority input contract. Only typed commands that prove their
//! binding to the authenticated owner, attempt and relevant observation may
//! reach the generated phase machine. Its snapshot determines all publication,
//! reservation and cleanup indexes. No byte handler chooses a next phase.

use super::{
    ArtifactId, FileLimits, FileRevision, MAX_CHUNK, MAX_WIRE_INT, NonZeroU64, PrincipalRef,
    RealmId, Result, STAGING_TTL_MS, StorageError, StoredVersion, Upload, UploadEvent,
    UploadIntent, UploadPhase, UploadStatus, Uuid, advance,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy)]
pub(super) struct Finalization<'a> {
    pub attempt: u64,
    pub size_bytes: u64,
    pub sha256: &'a str,
}

pub(super) enum SourcePresence {
    Complete,
    Missing,
}

pub(super) struct Observation {
    pub upload: Upload,
    pub size_bytes: u64,
    pub sha256: String,
}

pub(super) struct Reservations {
    pub owner: u64,
    pub total: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct Publication {
    file: FileRevision,
    created_at_ms: u64,
}

/// The durable lifecycle snapshot. An issued revision remains recorded after
/// deletion so that a stale expected head cannot restore a superseded version.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Transfer {
    pub upload: Upload,
    pub intent: UploadIntent,
    owner: PrincipalRef,
    phase: UploadPhase,
    deadline_ms: Option<u64>,
    sha256: Option<String>,
    publication: Option<Publication>,
}

impl Reservations {
    pub(super) fn account(&mut self, phase: UploadPhase, owner: u64, total: u64) -> Result<()> {
        match phase {
            UploadPhase::New => return Err(StorageError::Unavailable),
            UploadPhase::Staging | UploadPhase::Verifying | UploadPhase::Committed => {
                self.owner = self
                    .owner
                    .checked_add(owner)
                    .ok_or(StorageError::Unavailable)?;
                self.total = self
                    .total
                    .checked_add(total)
                    .ok_or(StorageError::Unavailable)?;
            }
            UploadPhase::Cancelled | UploadPhase::Expired | UploadPhase::Deleted => {}
        }
        Ok(())
    }
}

impl FileLimits {
    pub(super) fn validate(self) -> Result<()> {
        if !(1..=MAX_CHUNK).contains(&self.max_chunk_bytes)
            || [
                self.max_file_bytes,
                self.max_owner_bytes,
                self.max_total_bytes,
            ]
            .into_iter()
            .any(|n| n > MAX_WIRE_INT)
        {
            return Err(StorageError::InvalidRequest);
        }
        Ok(())
    }

    fn reserve(self, bytes: u64, used: Reservations) -> Result<()> {
        if bytes > self.max_file_bytes {
            return Err(StorageError::TooLarge);
        }
        if used
            .owner
            .checked_add(bytes)
            .is_none_or(|n| n > self.max_owner_bytes)
        {
            return Err(StorageError::OwnerQuota);
        }
        if used
            .total
            .checked_add(bytes)
            .is_none_or(|n| n > self.max_total_bytes)
        {
            return Err(StorageError::TotalQuota);
        }
        Ok(())
    }
}

pub(crate) fn digest_valid(hex: &str) -> bool {
    hex.len() == 64
        && hex
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl UploadIntent {
    pub(crate) fn validate(&self, owner: &PrincipalRef, realm: &RealmId) -> Result<()> {
        super::operation(&self.operation_id)?;
        let valid_type = |s: &str| {
            s.len() <= 255
                && !s.chars().any(char::is_control)
                && s.split_once('/').is_some_and(|(kind, subtype)| {
                    !kind.trim().is_empty() && !subtype.trim().is_empty()
                })
        };
        if owner.validate_qualified().is_err()
            || self.filename.trim().is_empty()
            || matches!(self.filename.as_str(), "." | "..")
            || self.filename.contains(['/', '\\'])
            || self.filename.chars().any(char::is_control)
            || self.filename.len() > 255
            || !valid_type(&self.media_type)
            || self
                .detected_media_type
                .as_deref()
                .is_some_and(|s| !valid_type(s))
            || self.origin.trim().is_empty()
            || self.origin.len() > 4096
            || self
                .expires_at_ms
                .is_some_and(|timestamp| timestamp > MAX_WIRE_INT)
            || self.result.as_ref().is_some_and(|e| {
                self.sources.is_empty()
                    || !digest_valid(&e.request_sha256)
                    || e.work_order_id
                        .as_ref()
                        .is_some_and(|id| id.trim().is_empty() || id.len() > 255)
            })
            || self.sources.len() > 256
            || self
                .sources
                .iter()
                .chain(&self.expected_head)
                .any(|file| file.realm != *realm || file.revision.get() > MAX_WIRE_INT)
        {
            return Err(StorageError::InvalidRequest);
        }
        Ok(())
    }
}

pub(super) fn check_head(
    owner: &PrincipalRef,
    intent: &UploadIntent,
    head: Option<&Transfer>,
    now_ms: u64,
) -> Result<()> {
    if let Some(expected) = &intent.expected_head {
        let current = head.ok_or(StorageError::NotFound)?.visible(now_ms)?;
        if current.owner != *owner {
            return Err(StorageError::NotFound);
        }
        if current.file != *expected
            || current
                .sources
                .iter()
                .any(|source| !intent.sources.contains(source))
        {
            return Err(StorageError::Conflict);
        }
    }
    Ok(())
}

impl Transfer {
    pub(super) fn validate_snapshot(&self) -> Result<()> {
        let published = self.publication.is_some();
        let verified = self.sha256.is_some();
        let complete = self.upload.offset == self.intent.size_bytes;
        let shape = match self.phase {
            UploadPhase::New => false,
            UploadPhase::Staging => !published && !verified && self.deadline_ms.is_some(),
            UploadPhase::Verifying => {
                !published && verified && complete && self.deadline_ms.is_some()
            }
            UploadPhase::Committed => {
                published && verified && complete && self.deadline_ms == self.intent.expires_at_ms
            }
            UploadPhase::Deleted => published && verified && complete && self.deadline_ms.is_none(),
            UploadPhase::Cancelled => !published && self.deadline_ms.is_none(),
            UploadPhase::Expired => {
                (!published || (verified && complete)) && self.deadline_ms.is_none()
            }
        };
        if !shape
            || self.upload.offset > self.intent.size_bytes
            || self.upload.attempt == 0
            || self
                .sha256
                .as_deref()
                .is_some_and(|hash| !digest_valid(hash))
        {
            return Err(StorageError::Unavailable);
        }
        Ok(())
    }

    pub(super) fn reserve(
        owner: &PrincipalRef,
        intent: &UploadIntent,
        now_ms: u64,
        limits: FileLimits,
        reserved: Reservations,
    ) -> Result<Self> {
        let deadline = now_ms
            .checked_add(STAGING_TTL_MS)
            .filter(|n| *n <= MAX_WIRE_INT)
            .ok_or(StorageError::InvalidRequest)?;
        let deadline = intent.expires_at_ms.map_or(deadline, |n| n.min(deadline));
        if now_ms >= deadline {
            return Err(StorageError::Expired);
        }
        limits.reserve(intent.size_bytes, reserved)?;
        let phase =
            advance(UploadPhase::New, UploadEvent::Reserve).ok_or(StorageError::Conflict)?;
        Ok(Self {
            upload: Upload {
                upload_id: Uuid::new_v4().to_string(),
                attempt: 1,
                offset: 0,
            },
            owner: owner.clone(),
            intent: intent.clone(),
            phase,
            deadline_ms: Some(deadline),
            sha256: None,
            publication: None,
        })
    }

    pub(super) fn replay_begin(self, intent: &UploadIntent) -> Result<Upload> {
        if self.intent != *intent {
            return Err(StorageError::Conflict);
        }
        advance(self.phase, UploadEvent::Reserve).ok_or(StorageError::Conflict)?;
        Ok(self.upload)
    }

    fn apply(&mut self, event: UploadEvent) -> Result<()> {
        self.phase = advance(self.phase, event).ok_or(StorageError::Conflict)?;
        Ok(())
    }

    fn attempt(&self, attempt: u64, now_ms: u64) -> Result<()> {
        if self.upload.attempt != attempt {
            return Err(StorageError::Conflict);
        }
        // A cleanup pass consumes the timer, not the reason for refusal.
        if self.phase == UploadPhase::Expired
            || self.deadline_ms.is_some_and(|deadline| deadline <= now_ms)
        {
            return Err(StorageError::Expired);
        }
        Ok(())
    }

    pub(super) fn restart(&mut self, attempt: u64, now_ms: u64) -> Result<()> {
        self.attempt(attempt, now_ms)?;
        let next = attempt
            .checked_add(1)
            .filter(|n| *n <= MAX_WIRE_INT)
            .ok_or(StorageError::Conflict)?;
        self.apply(UploadEvent::Restart)?;
        self.upload.attempt = next;
        self.upload.offset = 0;
        Ok(())
    }

    pub(super) fn append(
        &mut self,
        attempt: u64,
        offset: u64,
        bytes: usize,
        limits: FileLimits,
        now_ms: u64,
    ) -> Result<()> {
        self.attempt(attempt, now_ms)?;
        if offset != self.upload.offset {
            return Err(StorageError::Conflict);
        }
        let length = u64::try_from(bytes).map_err(|_| StorageError::TooLarge)?;
        if length == 0 {
            return Err(StorageError::InvalidRequest);
        }
        let next = offset.checked_add(length).ok_or(StorageError::TooLarge)?;
        if length > limits.max_chunk_bytes || next > self.intent.size_bytes {
            return Err(StorageError::TooLarge);
        }
        self.apply(UploadEvent::Append)?;
        self.upload.offset = next;
        Ok(())
    }

    pub(super) fn verify(
        &mut self,
        request: Finalization<'_>,
        now_ms: u64,
    ) -> Result<Option<StoredVersion>> {
        self.attempt(request.attempt, now_ms)?;
        if !digest_valid(request.sha256) {
            return Err(StorageError::InvalidRequest);
        }
        if request.size_bytes != self.intent.size_bytes
            || self.sha256.as_deref().is_some_and(|d| d != request.sha256)
        {
            return Err(StorageError::Conflict);
        }
        if request.size_bytes != self.upload.offset {
            return Err(StorageError::Integrity);
        }
        self.apply(UploadEvent::Verify)?;
        self.sha256 = Some(request.sha256.to_owned());
        match (self.phase, &self.publication) {
            (UploadPhase::Committed, Some(publication)) => Ok(Some(self.version(publication)?)),
            (UploadPhase::Verifying, None) => Ok(None),
            _ => Err(StorageError::Unavailable),
        }
    }

    pub(super) fn finish(
        &mut self,
        realm: &RealmId,
        head: Option<&Transfer>,
        observed: &Observation,
        sources: SourcePresence,
        now_ms: u64,
    ) -> Result<Result<StoredVersion>> {
        if observed.upload != self.upload {
            return Err(StorageError::Conflict);
        }
        let proof = if self.intent.size_bytes != observed.size_bytes
            || self.sha256.as_ref() != Some(&observed.sha256)
        {
            Err(StorageError::Integrity)
        } else if matches!(sources, SourcePresence::Missing) {
            Err(StorageError::NotFound)
        } else {
            check_head(&self.owner, &self.intent, head, now_ms)
        };
        if let Err(failure) = proof {
            self.apply(UploadEvent::Reject)?;
            self.deadline_ms = None;
            return Ok(Err(failure));
        }
        let (artifact_id, revision) = match &self.intent.expected_head {
            Some(previous) => (
                previous.artifact_id.clone(),
                previous
                    .revision
                    .checked_add(1)
                    .filter(|r| r.get() <= MAX_WIRE_INT)
                    .ok_or(StorageError::Conflict)?,
            ),
            None => (
                ArtifactId::new(Uuid::new_v4().to_string())
                    .map_err(|_| StorageError::Unavailable)?,
                NonZeroU64::MIN,
            ),
        };
        self.apply(UploadEvent::Publish)?;
        let publication = Publication {
            file: FileRevision {
                realm: realm.clone(),
                artifact_id,
                revision,
            },
            created_at_ms: now_ms,
        };
        let version = self.version(&publication)?;
        self.publication = Some(publication);
        self.deadline_ms = self.intent.expires_at_ms;
        Ok(Ok(version))
    }

    fn version(&self, publication: &Publication) -> Result<StoredVersion> {
        Ok(StoredVersion {
            file: publication.file.clone(),
            filename: self.intent.filename.clone(),
            media_type: self.intent.media_type.clone(),
            detected_media_type: self.intent.detected_media_type.clone(),
            size_bytes: self.intent.size_bytes,
            sha256: self.sha256.clone().ok_or(StorageError::Unavailable)?,
            owner: self.owner.clone(),
            created_at_ms: publication.created_at_ms,
            expires_at_ms: self.intent.expires_at_ms,
            sources: self.intent.sources.clone(),
            origin: self.intent.origin.clone(),
        })
    }

    pub(super) fn status(&self, now_ms: u64) -> Result<UploadStatus> {
        // Do not rely on a cleanup timer to deny access at the deadline.
        if self.deadline_ms.is_some_and(|at| at <= now_ms) {
            return Ok(UploadStatus::Expired);
        }
        Ok(match self.phase {
            UploadPhase::New => return Err(StorageError::Unavailable),
            UploadPhase::Staging => UploadStatus::Uploading {
                upload: self.upload.clone(),
            },
            UploadPhase::Verifying => UploadStatus::Verifying,
            UploadPhase::Committed => UploadStatus::Committed {
                version: self
                    .version(self.publication.as_ref().ok_or(StorageError::Unavailable)?)?,
            },
            UploadPhase::Cancelled => UploadStatus::Cancelled,
            UploadPhase::Expired | UploadPhase::Deleted => UploadStatus::Expired,
        })
    }

    pub(super) fn visible(&self, now_ms: u64) -> Result<StoredVersion> {
        match self.status(now_ms)? {
            UploadStatus::Committed { version } => Ok(version),
            _ => Err(StorageError::NotFound),
        }
    }

    pub(super) fn cancel(&mut self, attempt: u64, now_ms: u64) -> Result<()> {
        self.attempt(attempt, now_ms)?;
        self.apply(UploadEvent::Cancel)?;
        self.deadline_ms = None;
        Ok(())
    }

    pub(super) fn expire(&mut self, now_ms: u64) -> Result<()> {
        if self.deadline_ms.is_none_or(|deadline| deadline > now_ms) {
            return Err(StorageError::Conflict);
        }
        self.apply(UploadEvent::Expire)?;
        self.deadline_ms = None;
        Ok(())
    }

    pub(super) fn delete(&mut self, now_ms: u64) -> Result<()> {
        self.visible(now_ms)?;
        self.apply(UploadEvent::Delete)?;
        self.deadline_ms = None;
        Ok(())
    }
}
