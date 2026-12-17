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
    storage::{ResultProvenance, StoredVersion, UploadIntent, UploadStatus, digest_valid},
};

#[cfg(test)]
mod tests;

impl FileService {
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
        let result = Registration {
            service: self,
            actor,
            work: work.copied(),
            request: &request,
        }
        .register(reader);
        let pin = match &result {
            Ok(FileReply::WorkResult { file, .. }) => file.clone(),
            Ok(FileReply::Version(version)) => version.file.clone(),
            _ => request.file,
        };
        self.observed(actor, Some(&pin), "register_result", result)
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

    fn intent(&self) -> Result<UploadIntent, FileError> {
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
                request_sha256: format!("{:x}", Sha256::digest(binding)),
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

    fn register(&self, reader: impl Read) -> Result<FileReply, FileError> {
        let request = self.request;
        let id = operation(&request.operation_id)?;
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
        let (upload, status) = self.service.with_consistent_access(|| {
            let intent = self.intent()?;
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
        let upload = match status {
            Some(UploadStatus::Committed { version }) => {
                return self
                    .service
                    .with_consistent_access(|| self.reply(version, id));
            }
            Some(UploadStatus::Cancelled) => return Err(FileError::Conflict),
            Some(UploadStatus::Expired) => return Err(FileError::Expired),
            Some(UploadStatus::Verifying) => upload,
            Some(UploadStatus::Uploading { .. }) | None => self.transfer(upload, reader)?,
        };

        // Verification can scan large outputs. Keep custody available for
        // revocation while hashing, then check again at publication.
        let verified = store.verify_result_bytes(
            owner,
            &upload,
            self.request.size_bytes,
            &self.request.sha256,
            now_ms()?,
        )?;
        self.service.with_consistent_access(|| {
            self.authorize()?;
            let version = store.publish_result(owner, verified, now_ms()?)?;
            self.reply(version, id)
        })
    }

    fn transfer(&self, mut upload: Upload, mut reader: impl Read) -> Result<Upload, FileError> {
        if upload.offset != 0 {
            return Err(FileError::Conflict);
        }
        let size = self.request.size_bytes;
        let mut buffer = vec![0; self.service.limits().max_chunk_bytes as usize];
        while upload.offset < size {
            let n = (size - upload.offset).min(buffer.len() as u64) as usize;
            self.authorize()?;
            reader
                .read_exact(&mut buffer[..n])
                .map_err(|error| match error.kind() {
                    io::ErrorKind::UnexpectedEof => FileError::Integrity,
                    _ => FileError::Unavailable,
                })?;
            upload = self.service.with_consistent_access(|| {
                self.authorize()?;
                Ok::<_, FileError>(self.service.store.append(
                    self.owner(),
                    &upload.upload_id,
                    upload.attempt,
                    upload.offset,
                    &buffer[..n],
                    now_ms()?,
                )?)
            })?;
        }
        loop {
            self.authorize()?;
            match reader.read(&mut buffer[..1]) {
                Ok(0) => return Ok(upload),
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
