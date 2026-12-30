//! Registration of an output stream supplied by an authorized host tool.
//! The service records the input and verifies the output bytes. It makes
//! no claim about the tool, file format or correctness of the analysis.

use std::{
    collections::BTreeSet,
    io::{self, Read},
};

use meerkat_core::{
    artifact::{FileRevision, FileRight},
    auth::PrincipalRef,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    FileError, FileReply, FileResultRequest, FileService, Upload,
    access::FileWork,
    now_ms, operation,
    storage::{
        ResultProvenance, StoredVersion, UploadIntent, UploadStatus, VerifiedUpload, digest_valid,
    },
};

#[cfg(test)]
mod tests;

/// Opaque cursor for a single attempt. It contains no grant, live work
/// observation, reader, graph guard or means of opening the staged bytes.
#[must_use]
pub struct PendingResult {
    owner: PrincipalRef,
    request: FileResultRequest,
    binding: String,
    upload: Upload,
    needs_stream: bool,
}

impl PendingResult {
    /// False on a frozen or committed replay. Skip reading the host file
    /// and proceed directly to verification in that case.
    pub fn needs_stream(&self) -> bool {
        self.needs_stream
    }

    pub fn offset(&self) -> u64 {
        self.upload.offset
    }
}

/// An observation of the staged bytes. The file store accepts or rejects
/// this proof only at publication under current authority.
#[must_use]
pub struct VerifiedResult {
    request: FileResultRequest,
    binding: String,
    proof: VerifiedUpload,
}

impl FileService {
    /// Start or replay a registration under the current order, then release
    /// the graph guard before reading the next chunk from the host.
    pub fn begin_result(
        &self,
        actor: &PrincipalRef,
        work: Option<&FileWork<'_>>,
        request: FileResultRequest,
    ) -> Result<PendingResult, FileError> {
        let result = Registration {
            service: self,
            actor,
            work: work.copied(),
            request: &request,
        }
        .begin();
        self.observed(actor, Some(&request.file), "begin_result", result)
    }

    /// Append one bounded chunk under freshly acquired order authority.
    /// The caller checks that the host stream ends at the declared length.
    pub fn append_result(
        &self,
        actor: &PrincipalRef,
        work: Option<&FileWork<'_>>,
        mut pending: PendingResult,
        bytes: &[u8],
    ) -> Result<PendingResult, FileError> {
        if !pending.needs_stream {
            return Err(FileError::Conflict);
        }
        let registration = Registration {
            service: self,
            actor,
            work: work.copied(),
            request: &pending.request,
        };
        pending.upload = self.with_consistent_access(|| {
            registration.reauthorize(&pending.binding)?;
            let upload = &pending.upload;
            Ok::<_, FileError>(self.store.append(
                registration.owner(),
                &upload.upload_id,
                upload.attempt,
                upload.offset,
                bytes,
                now_ms()?,
            )?)
        })?;
        Ok(pending)
    }

    /// Verify the store's private staging object outside graph and grant
    /// custody. No bytes, metadata or result reference can escape here.
    pub fn verify_pending_result(
        &self,
        pending: PendingResult,
    ) -> Result<VerifiedResult, FileError> {
        let proof = self.store.verify_result_bytes(
            &pending.owner,
            &pending.upload,
            pending.request.size_bytes,
            &pending.request.sha256,
            now_ms()?,
        )?;
        Ok(VerifiedResult {
            request: pending.request,
            binding: pending.binding,
            proof,
        })
    }

    /// Reacquire the accepted order before presenting the verification.
    /// Every input, the holder and the current lease must still be live.
    pub fn publish_result(
        &self,
        actor: &PrincipalRef,
        work: Option<&FileWork<'_>>,
        verified: VerifiedResult,
    ) -> Result<FileReply, FileError> {
        let registration = Registration {
            service: self,
            actor,
            work: work.copied(),
            request: &verified.request,
        };
        let result = registration.publish(&verified.binding, verified.proof);
        registration.observe(result)
    }

    /// Register one tool output. The request names the direct input or one
    /// member of the accepted order's complete, immutable input set. All
    /// required inputs constrain a delegated output, independently of what
    /// the tool did with them. The host supplies a finite reader at byte zero
    /// and holds any accepted order and current holder throughout the call.
    ///
    /// Retry with the same request and a fresh reader. An unfinished stream
    /// restarts under a new attempt. Frozen or committed bytes are reused.
    /// No host path or output bytes belong in the request or reply.
    pub fn register_result(
        &self,
        actor: &PrincipalRef,
        work: Option<&FileWork<'_>>,
        request: FileResultRequest,
        reader: impl Read,
    ) -> Result<FileReply, FileError> {
        let registration = Registration {
            service: self,
            actor,
            work: work.copied(),
            request: &request,
        };
        registration.observe(registration.register(reader))
    }
}

struct Registration<'a> {
    service: &'a FileService,
    actor: &'a PrincipalRef,
    work: Option<FileWork<'a>>,
    request: &'a FileResultRequest,
}

impl Registration<'_> {
    fn owner(&self) -> &PrincipalRef {
        self.work.map_or(self.actor, |order| order.initiator)
    }

    fn inputs(&self) -> &[FileRevision] {
        self.work
            .map_or(std::slice::from_ref(&self.request.file), |w| w.inputs)
    }

    fn authorize(&self) -> Result<(), FileError> {
        for file in self.inputs() {
            for right in [FileRight::Read, FileRight::Derive] {
                if let Some(order) = &self.work {
                    // Includes the initiator and current holder, lease
                    // and inherited restrictions on every source.
                    self.service.authorize_for_work(file, right, order)?;
                } else {
                    self.service.authorize(self.actor, file, right)?;
                }
            }
        }
        Ok(())
    }

    fn binding(&self) -> Result<String, FileError> {
        // Bind to the immutable terms. A renewable holder lease is checked
        // on each use and is never authority retained in the result.
        let terms = self.work.map(|w| {
            (
                w.order_id,
                w.inputs,
                w.rights,
                w.grant_temporary,
                w.expires_at_ms,
            )
        });
        let binding = serde_json::to_vec(&(
            "meerkat.files.result.v1",
            self.owner(),
            self.actor,
            terms,
            self.request,
        ))
        .map_err(|_| FileError::InvalidRequest)?;
        Ok(format!("{:x}", Sha256::digest(binding)))
    }

    fn reauthorize(&self, binding: &str) -> Result<(), FileError> {
        if self.work.is_some_and(|w| self.actor != w.holder) || self.binding()? != binding {
            return Err(FileError::Denied);
        }
        self.authorize()
    }

    fn intent(&self, binding: &str) -> Result<UploadIntent, FileError> {
        let mut intent = UploadIntent {
            operation_id: self.request.operation_id.clone(),
            filename: self.request.filename.clone(),
            media_type: self.request.media_type.clone(),
            detected_media_type: None,
            size_bytes: self.request.size_bytes,
            expected_head: None,
            expires_at_ms: None,
            sources: self.inputs().to_vec(),
            origin: "tool_result".into(),
            result: Some(ResultProvenance {
                request_sha256: binding.to_owned(),
                work_order_id: self.work.map(|w| w.order_id.to_owned()),
            }),
        };
        intent.validate(self.owner(), &self.request.file.realm)?;
        // Preflight the entire set before activating any temporary grant.
        if let Some(order) = &self.work {
            for input in self.inputs() {
                self.service.check_for_work(input, order)?;
            }
        } else {
            self.authorize()?;
        }
        for input in self.inputs() {
            if let Some(end) = self.service.store.stat(input, now_ms()?)?.expires_at_ms {
                intent.expires_at_ms =
                    Some(intent.expires_at_ms.map_or(end, |prior| prior.min(end)));
            }
        }
        Ok(intent)
    }

    fn begin(&self) -> Result<PendingResult, FileError> {
        let request = self.request;
        operation(&request.operation_id)?;
        if !digest_valid(&request.sha256) {
            return Err(FileError::InvalidRequest);
        }
        if let Some(order) = self.work
            && (self.actor != order.holder
                || !order.inputs.contains(&request.file)
                || order.inputs.iter().collect::<BTreeSet<_>>().len() != order.inputs.len()
                || !order.rights.contains(&FileRight::Derive))
        {
            return Err(FileError::Denied);
        }
        let store = &self.service.store;
        let owner = self.owner();
        let binding = self.binding()?;
        let (upload, status) = self.service.with_consistent_access(|| {
            let intent = self.intent(&binding)?;
            // Reserve or fence the previous attempt while still under the
            // same custody as the lookup. Every reader starts at byte zero.
            let prior = store.by_operation(owner, &intent.operation_id, now_ms()?)?;
            if prior
                .as_ref()
                .is_some_and(|(existing, _)| existing != &intent)
            {
                return Err(FileError::Conflict);
            }
            if let Some(order) = &self.work {
                for input in self.inputs() {
                    self.service.ensure_for_work(input, order)?;
                }
                self.authorize()?;
            }
            let status = prior.map(|(_, status)| status);
            let upload = match &status {
                Some(UploadStatus::Uploading { upload }) => {
                    store.restart(owner, &upload.upload_id, upload.attempt, now_ms()?)?
                }
                _ => store.begin(owner, &intent, now_ms()?)?,
            };
            Ok((upload, status))
        })?;
        let needs_stream = match status {
            Some(UploadStatus::Cancelled) => return Err(FileError::Conflict),
            Some(UploadStatus::Expired) => return Err(FileError::Expired),
            Some(UploadStatus::Verifying | UploadStatus::Committed { .. }) => false,
            Some(UploadStatus::Uploading { .. }) | None => true,
        };
        if needs_stream && upload.offset != 0 {
            return Err(FileError::Conflict);
        }
        Ok(PendingResult {
            owner: owner.clone(),
            request: request.clone(),
            binding,
            upload,
            needs_stream,
        })
    }

    fn register(&self, reader: impl Read) -> Result<FileReply, FileError> {
        let mut pending = self.begin()?;
        if pending.needs_stream() {
            pending = self.transfer(pending, reader)?;
        }
        let verified = self.service.verify_pending_result(pending)?;
        self.publish(&verified.binding, verified.proof)
    }

    fn publish(&self, binding: &str, proof: VerifiedUpload) -> Result<FileReply, FileError> {
        self.service.with_consistent_access(|| {
            self.reauthorize(binding)?;
            let version = self
                .service
                .store
                .publish_result(self.owner(), proof, now_ms()?)?;
            self.reply(version, operation(&self.request.operation_id)?)
        })
    }

    fn observe(&self, result: Result<FileReply, FileError>) -> Result<FileReply, FileError> {
        let pin = match &result {
            Ok(FileReply::WorkResult { file, .. }) => file.clone(),
            Ok(FileReply::Version(version)) => version.file.clone(),
            _ => self.request.file.clone(),
        };
        self.service
            .observed(self.actor, Some(&pin), "register_result", result)
    }

    fn transfer(
        &self,
        mut pending: PendingResult,
        mut reader: impl Read,
    ) -> Result<PendingResult, FileError> {
        let size = self.request.size_bytes;
        let mut buffer = vec![0; self.service.limits().max_chunk_bytes as usize];
        while pending.offset() < size {
            let n = (size - pending.offset()).min(buffer.len() as u64) as usize;
            self.authorize()?;
            reader
                .read_exact(&mut buffer[..n])
                .map_err(|error| match error.kind() {
                    io::ErrorKind::UnexpectedEof => FileError::Integrity,
                    _ => FileError::Unavailable,
                })?;
            pending = self.service.append_result(
                self.actor,
                self.work.as_ref(),
                pending,
                &buffer[..n],
            )?;
        }
        loop {
            self.authorize()?;
            match reader.read(&mut buffer[..1]) {
                Ok(0) => return Ok(pending),
                Ok(_) => return Err(FileError::Integrity),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(FileError::Unavailable),
            }
        }
    }

    fn reply(&self, version: StoredVersion, id: Uuid) -> Result<FileReply, FileError> {
        self.authorize()?;
        self.service
            .authorize(self.owner(), &version.file, FileRight::Read)?;
        if &version.owner != self.owner()
            || version.sources != self.inputs()
            || version.size_bytes != self.request.size_bytes
            || version.sha256 != self.request.sha256
        {
            return Err(FileError::Integrity);
        }
        if let Some(order) = self.work {
            // A holder can cite this result without inheriting the
            // initiator's metadata, independent access or delivery rights.
            Ok(FileReply::WorkResult {
                file: version.file,
                operation_id: id,
                order_id: order.order_id.to_owned(),
            })
        } else {
            Ok(FileReply::Version(Box::new(
                self.service.project(self.actor, version)?,
            )))
        }
    }
}
