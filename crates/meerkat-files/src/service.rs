//! Owner composition for a single host realm. A source check always consults
//! the live grant authority, including after a report has been registered.
use super::*;
use crate::access::{FileWork, Grant};
use crate::storage::{UploadIntent, UploadStatus};
use meerkat_core::artifact::{FileRevision, FileRight};
use std::collections::BTreeSet;
use uuid::Uuid;

pub fn operation(key: &str) -> Result<Uuid, FileError> {
    Ok(storage::operation(key)?)
}

fn qualify(actor: &PrincipalRef) -> Result<(), FileError> {
    actor.validate_qualified().map_err(|_| FileError::Denied)
}

/// Limit a projection to what the caller can use at this instant. A missing
/// ancestor has exactly the same external behavior as an invisible revision.
struct Visibility {
    rights: Vec<FileRight>,
    expires: Option<u64>,
}
impl Visibility {
    fn shorten(&mut self, deadline: Option<u64>) {
        if let Some(end) = deadline {
            self.expires = Some(self.expires.map_or(end, |old| old.min(end)));
        }
    }
}
impl FileService {
    fn visible_rights(
        &self,
        actor: &PrincipalRef,
        record: &StoredVersion,
    ) -> Result<Visibility, FileError> {
        let mut visible = Visibility {
            rights: self.access.rights(actor, &record.owner, &record.file)?,
            expires: record.expires_at_ms,
        };
        if !visible.rights.contains(&FileRight::Read) {
            return Err(FileError::NotFound);
        }
        visible.shorten(
            self.access
                .read_expiry(actor, &record.owner, &record.file)?,
        );
        // A return grant on a report is bounded by the report creator's
        // ongoing source rights as well as those of the current reader.
        let mut pending: Vec<_> = record
            .sources
            .iter()
            .map(|f| (record.owner.clone(), f.clone()))
            .collect();
        let mut seen = BTreeSet::new();
        while let Some((creator, file)) = pending.pop() {
            if !seen.insert((creator.clone(), file.clone())) {
                continue;
            }
            let source = self.store.stat(&file, now_ms()?)?;
            let rights = self.access.rights(actor, &source.owner, &file)?;
            if !rights.contains(&FileRight::Read) {
                return Err(FileError::NotFound);
            }
            visible.rights.retain(|right| rights.contains(right));
            visible.shorten(source.expires_at_ms);
            visible.shorten(self.access.read_expiry(actor, &source.owner, &file)?);
            if &creator != actor {
                let issuer = self.access.rights(&creator, &source.owner, &file)?;
                if !issuer.contains(&FileRight::Read) || !issuer.contains(&FileRight::Reshare) {
                    return Err(FileError::NotFound);
                }
                visible.rights.retain(|right| issuer.contains(right));
                visible.shorten(self.access.read_expiry(&creator, &source.owner, &file)?);
            }
            pending.extend(
                source
                    .sources
                    .into_iter()
                    .map(|f| (source.owner.clone(), f)),
            );
        }
        Ok(visible)
    }

    fn visible(
        &self,
        actor: &PrincipalRef,
        file: &FileRevision,
    ) -> Result<(StoredVersion, Visibility), FileError> {
        qualify(actor)?;
        let record = self.store.stat(file, now_ms()?)?;
        let visibility = self.visible_rights(actor, &record)?;
        Ok((record, visibility))
    }

    pub fn authorize(
        &self,
        actor: &PrincipalRef,
        file: &FileRevision,
        right: FileRight,
    ) -> Result<(), FileError> {
        self.with_consistent_access(|| {
            let (_, v) = self.visible(actor, file)?;
            if v.rights.contains(&right) {
                Ok(())
            } else {
                Err(FileError::Denied)
            }
        })
    }

    fn view(record: StoredVersion, visibility: Visibility, manage: bool) -> FileVersion {
        let can_create_version = manage && record.sources.is_empty();
        FileVersion {
            file: record.file,
            filename: record.filename,
            media_type: record.media_type,
            detected_media_type: record.detected_media_type,
            size_bytes: record.size_bytes,
            sha256: record.sha256,
            owner: record.owner,
            created_at_ms: record.created_at_ms,
            expires_at_ms: record.expires_at_ms,
            sources: record.sources,
            origin: record.origin,
            rights: visibility.rights,
            can_delete: manage,
            can_manage_grants: manage,
            can_create_version,
            derived: None,
            access_expires_at_ms: visibility.expires,
            work_order_id: None,
        }
    }

    pub(crate) fn project(
        &self,
        actor: &PrincipalRef,
        record: StoredVersion,
    ) -> Result<FileVersion, FileError> {
        let visibility = self.visible_rights(actor, &record)?;
        let manage = actor == &record.owner;
        let mut result = Self::view(record, visibility, manage);
        // A private return to the input owner must be traceable to the
        // order it answers. Ordinary readers cannot inspect work links.
        let returned_to_source = match result.sources.as_slice() {
            [source] if !manage && result.rights.contains(&FileRight::Deliver) => {
                &self.store.stat(source, now_ms()?)?.owner == actor
            }
            _ => false,
        };
        if manage || returned_to_source {
            result.work_order_id = self.store.result_order_id(&result.file, now_ms()?)?;
        }
        Ok(result)
    }

    /// Resolve only this revision, without enumerating downstream reports.
    pub fn metadata(
        &self,
        actor: &PrincipalRef,
        file: &FileRevision,
    ) -> Result<FileVersion, FileError> {
        self.observed(
            actor,
            Some(file),
            "metadata",
            self.with_consistent_access(|| {
                qualify(actor)?;
                self.project(actor, self.store.stat(file, now_ms()?)?)
            }),
        )
    }

    pub fn stat(
        &self,
        actor: &PrincipalRef,
        file: &FileRevision,
    ) -> Result<FileVersion, FileError> {
        self.with_consistent_access(|| {
            let mut projection = self.metadata(actor, file)?;
            let mut children = Vec::new();
            let mut after = None;
            loop {
                let page = self.store.children(file, after.as_ref(), 100, now_ms()?)?;
                let done = page.len() < 100;
                for row in page {
                    after = Some(row.file.clone());
                    if row.sources.contains(file) {
                        match self.visible_rights(actor, &row) {
                            Ok(_) => children.push(row.file),
                            Err(FileError::NotFound) => {}
                            Err(e) => return Err(e),
                        }
                    }
                }
                if done {
                    break;
                }
            }
            projection.derived = Some(children);
            Ok(projection)
        })
    }

    fn page(
        &self,
        actor: &PrincipalRef,
        filter: Option<&FileRevision>,
        mut after: Option<FileRevision>,
        limit: Option<usize>,
    ) -> Result<FileReply, FileError> {
        let limit = limit.unwrap_or(50);
        if !(1..=100).contains(&limit) {
            return Err(FileError::InvalidRequest);
        }
        if let Some(file) = filter {
            self.authorize(actor, file, FileRight::Read)?;
            if after
                .as_ref()
                .is_some_and(|a| a.artifact_id != file.artifact_id)
            {
                return Err(FileError::InvalidRequest);
            }
        }
        let mut files: Vec<FileVersion> = Vec::with_capacity(limit);
        loop {
            let page = self.store.list(after.as_ref(), 100, now_ms()?)?;
            let done = page.len() < 100;
            for row in page {
                after = Some(row.file.clone());
                if filter.is_some_and(|f| row.file.artifact_id != f.artifact_id) {
                    continue;
                }
                match self.project(actor, row) {
                    Ok(_) if files.len() == limit => {
                        let next_cursor = files.last().map(|v| v.file.clone());
                        return Ok(FileReply::Page { files, next_cursor });
                    }
                    Ok(v) => files.push(v),
                    Err(FileError::NotFound) => {}
                    Err(e) => return Err(e),
                }
            }
            if done {
                break;
            }
        }
        Ok(FileReply::Page {
            files,
            next_cursor: None,
        })
    }

    fn direct_upload(&self, actor: &PrincipalRef, id: &str) -> Result<UploadIntent, FileError> {
        qualify(actor)?;
        let intent = self.store.intent(actor, id)?;
        if intent.result.is_some() {
            return Err(FileError::NotFound);
        }
        Ok(intent)
    }

    fn may_derive(&self, actor: &PrincipalRef, sources: &[FileRevision]) -> Result<(), FileError> {
        for source in sources {
            self.authorize(actor, source, FileRight::Derive)?;
        }
        Ok(())
    }

    pub fn append(
        &self,
        actor: &PrincipalRef,
        upload_id: &str,
        attempt: u64,
        offset: u64,
        bytes: &[u8],
    ) -> Result<Upload, FileError> {
        let intent = self.direct_upload(actor, upload_id)?;
        self.may_derive(actor, &intent.sources)?;
        Ok(self
            .store
            .append(actor, upload_id, attempt, offset, bytes, now_ms()?)?)
    }

    pub fn read_range(
        &self,
        actor: &PrincipalRef,
        file: &FileRevision,
        offset: u64,
        length: u64,
    ) -> Result<Vec<u8>, FileError> {
        self.observed(
            actor,
            Some(file),
            "read_range",
            self.with_consistent_access(|| {
                self.authorize(actor, file, FileRight::Read)?;
                Ok(self.store.read_range(file, offset, length, now_ms()?)?)
            }),
        )
    }

    fn direct_status(&self, actor: &PrincipalRef, id: &str) -> Result<FileStatus, FileError> {
        self.direct_upload(actor, id)?;
        Ok(match self.store.status(actor, id, now_ms()?)? {
            UploadStatus::Uploading { upload } => FileStatus::Uploading { upload },
            UploadStatus::Committed { version } => FileStatus::Committed {
                version: Box::new(self.project(actor, version)?),
            },
            UploadStatus::Verifying => FileStatus::Verifying,
            UploadStatus::Cancelled => FileStatus::Cancelled,
            UploadStatus::Expired => FileStatus::Expired,
        })
    }

    pub(crate) fn execute(
        &self,
        actor: &PrincipalRef,
        command: FileCommand,
    ) -> Result<FileReply, FileError> {
        qualify(actor)?;
        use FileCommand as C;
        // Never hold the grant publication boundary over
        // transfer verification. The store checks the expected head at commit.
        match command {
            C::Finalize {
                upload_id,
                attempt,
                size_bytes,
                sha256,
            } => {
                let intent = self.direct_upload(actor, &upload_id)?;
                if !intent.sources.is_empty() {
                    self.may_derive(actor, &intent.sources)?;
                    let upload = Upload {
                        upload_id,
                        attempt,
                        offset: size_bytes,
                    };
                    let verified = self.store.verify_result_bytes(
                        actor,
                        &upload,
                        size_bytes,
                        &sha256,
                        now_ms()?,
                    )?;
                    return self.with_consistent_access(|| {
                        self.may_derive(actor, &intent.sources)?;
                        let result = self.store.publish_result(actor, verified, now_ms()?)?;
                        Ok(FileReply::Version(Box::new(self.project(actor, result)?)))
                    });
                }
                let result = self.store.finalize(
                    actor,
                    &upload_id,
                    attempt,
                    size_bytes,
                    &sha256,
                    now_ms()?,
                )?;
                self.with_consistent_access(|| {
                    Ok(FileReply::Version(Box::new(self.project(actor, result)?)))
                })
            }
            other => self.with_consistent_access(|| self.control(actor, other)),
        }
    }

    fn control(&self, actor: &PrincipalRef, command: FileCommand) -> Result<FileReply, FileError> {
        use FileCommand as C;
        let now = now_ms()?;
        Ok(match command {
            C::Limits {} => FileReply::Limits(self.limits()),
            C::Begin {
                operation_id,
                filename,
                media_type,
                size_bytes,
                expected_head,
                expires_at_ms,
            } => {
                operation(&operation_id)?;
                if let Some(file) = &expected_head {
                    let (head, _) = self.visible(actor, file)?;
                    if actor != &head.owner || !head.sources.is_empty() {
                        return Err(FileError::Denied);
                    }
                }
                let intent = UploadIntent {
                    operation_id,
                    filename,
                    media_type,
                    size_bytes,
                    expected_head,
                    detected_media_type: None,
                    expires_at_ms,
                    sources: vec![],
                    origin: "upload".into(),
                    result: None,
                };
                FileReply::Upload(self.store.begin(actor, &intent, now)?)
            }
            C::BeginResult {
                operation_id,
                filename,
                media_type,
                size_bytes,
                sources,
                expires_at_ms,
            } => {
                operation(&operation_id)?;
                if sources.is_empty()
                    || sources.len() > 256
                    || sources.iter().collect::<BTreeSet<_>>().len() != sources.len()
                {
                    return Err(FileError::InvalidRequest);
                }
                self.may_derive(actor, &sources)?;
                let intent = UploadIntent {
                    operation_id,
                    filename,
                    media_type,
                    size_bytes,
                    sources,
                    expires_at_ms,
                    expected_head: None,
                    detected_media_type: None,
                    origin: "tool_result".into(),
                    result: None,
                };
                FileReply::Upload(self.store.begin(actor, &intent, now)?)
            }
            C::Restart { upload_id, attempt } => {
                let intent = self.direct_upload(actor, &upload_id)?;
                self.may_derive(actor, &intent.sources)?;
                FileReply::Upload(self.store.restart(actor, &upload_id, attempt, now)?)
            }
            C::Cancel { upload_id, attempt } => {
                self.direct_upload(actor, &upload_id)?;
                self.store.cancel(actor, &upload_id, attempt, now)?;
                FileReply::Cancelled { cancelled: true }
            }
            C::Status { upload_id } => FileReply::Status(self.direct_status(actor, &upload_id)?),
            C::Stat { file } => FileReply::Version(Box::new(self.stat(actor, &file)?)),
            C::List { after, limit } => return self.page(actor, None, after, limit),
            C::Versions { file, after, limit } => {
                return self.page(actor, Some(&file), after, limit);
            }
            C::Usage {} => FileReply::Usage(self.store.usage(actor, now)?),
            C::Share {
                file,
                grantee,
                rights,
                expires_at_ms,
                operation_id,
            } => {
                let (row, v) = self.visible(actor, &file)?;
                if !v.rights.contains(&FileRight::Reshare)
                    || !rights.iter().all(|r| v.rights.contains(r))
                {
                    return Err(FileError::Denied);
                }
                for input in &row.sources {
                    let (_, allowed) = self
                        .visible(&grantee, input)
                        .map_err(|_| FileError::Denied)?;
                    if !rights.iter().all(|r| allowed.rights.contains(r)) {
                        return Err(FileError::Denied);
                    }
                }
                FileReply::Grant(self.access.share(
                    actor,
                    &row.owner,
                    &file,
                    grantee,
                    rights,
                    expires_at_ms,
                    operation(&operation_id)?,
                )?)
            }
            C::Grants { file } => {
                let (row, _) = self.visible(actor, &file)?;
                FileReply::Grants {
                    grants: self.access.grants(actor, &row.owner, &file)?,
                }
            }
            C::Revoke { file, grant_id } => {
                let (row, _) = self.visible(actor, &file)?;
                self.access.revoke(actor, &row.owner, &file, &grant_id)?;
                FileReply::Revoked { revoked: true }
            }
            C::Delete { file } => {
                let (row, _) = self.visible(actor, &file)?;
                if actor != &row.owner {
                    return Err(FileError::Denied);
                }
                self.store.delete(&file, now)?;
                FileReply::Deleted { deleted: true }
            }
            C::Finalize { .. } => return Err(FileError::InvalidRequest),
        })
    }
}

impl FileService {
    // The current order can cover the named input only. Its grant cannot
    // convey rights on an unnamed ancestor of a derived input.
    fn work_input(
        &self,
        file: &FileRevision,
        work: &FileWork<'_>,
    ) -> Result<(StoredVersion, Visibility), FileError> {
        let (record, mut visibility) = self.visible(work.initiator, file)?;
        let requested = |held: &Visibility| work.rights.iter().all(|r| held.rights.contains(r));
        if !requested(&visibility) {
            return Err(FileError::Denied);
        }
        for source in &record.sources {
            let (_, ancestor) = self.visible(work.holder, source)?;
            if !requested(&ancestor) {
                return Err(FileError::Denied);
            }
            visibility.shorten(ancestor.expires);
        }
        visibility.shorten(Some(work.expires_at_ms));
        visibility.shorten(work.holder_lease_expires_at_ms);
        visibility.rights.retain(|r| work.rights.contains(r));
        Ok((record, visibility))
    }

    pub fn check_for_work(
        &self,
        file: &FileRevision,
        work: &FileWork<'_>,
    ) -> Result<(), FileError> {
        self.with_consistent_access(|| {
            let (record, _) = self.work_input(file, work)?;
            Ok(self.access.check_for_work(&record.owner, file, work)?)
        })
    }

    pub fn ensure_for_work(
        &self,
        file: &FileRevision,
        work: &FileWork<'_>,
    ) -> Result<(), FileError> {
        self.observed(
            work.holder,
            Some(file),
            "ensure_for_work",
            self.with_consistent_access(|| {
                let (record, _) = self.work_input(file, work)?;
                Ok(self.access.ensure_for_work(&record.owner, file, work)?)
            }),
        )
    }

    pub fn share_for_work(
        &self,
        file: &FileRevision,
        work: &FileWork<'_>,
    ) -> Result<Grant, FileError> {
        self.observed(
            work.holder,
            Some(file),
            "share_for_work",
            self.with_consistent_access(|| {
                let (record, _) = self.work_input(file, work)?;
                Ok(self.access.share_for_work(&record.owner, file, work)?)
            }),
        )
    }

    pub fn authorize_for_work(
        &self,
        file: &FileRevision,
        right: FileRight,
        work: &FileWork<'_>,
    ) -> Result<(), FileError> {
        self.with_consistent_access(|| {
            let (record, _) = self.work_input(file, work)?;
            Ok(self
                .access
                .authorize_for_work(&record.owner, file, right, work)?)
        })
    }

    /// Bind a successful work closure to the committed output for this
    /// operation and the entire immutable input set, including after restart.
    pub fn verify_result(
        &self,
        initiator: &PrincipalRef,
        file: &FileRevision,
        inputs: &[FileRevision],
        operation_id: Uuid,
        order_id: &str,
    ) -> Result<(), FileError> {
        self.observed(
            initiator,
            Some(file),
            "verify_result",
            self.with_consistent_access(|| {
                let (result, _) = self.visible(initiator, file)?;
                let required: BTreeSet<_> = inputs.iter().collect();
                if initiator != &result.owner
                    || required.is_empty()
                    || required.len() != inputs.len()
                    || result.sources.len() != required.len()
                    || required != result.sources.iter().collect()
                    || self.store.operation_id(file)? != operation_id.to_string()
                    || self.store.result_order_id(file, now_ms()?)?.as_deref() != Some(order_id)
                {
                    return Err(FileError::Denied);
                }
                Ok(())
            }),
        )
    }

    /// The host holds the accepted lease for the duration of the operation.
    /// No order conveys lifecycle, sharing or outward delivery authority.
    pub fn command_with_work(
        &self,
        actor: &PrincipalRef,
        command: FileCommand,
        work: &FileWork<'_>,
    ) -> Result<FileReply, FileError> {
        if actor != work.holder {
            return Err(FileError::Denied);
        }
        match command {
            FileCommand::Stat { file } => self.observed(
                actor,
                Some(&file),
                "work_stat",
                self.with_consistent_access(|| {
                    let (record, visibility) = self.work_input(&file, work)?;
                    self.access.ensure_for_work(&record.owner, &file, work)?;
                    self.access
                        .authorize_for_work(&record.owner, &file, FileRight::Read, work)?;
                    let mut projected = Self::view(record, visibility, false);
                    projected.work_order_id = Some(work.order_id.to_owned());
                    Ok(FileReply::Version(Box::new(projected)))
                }),
            ),
            _ => Err(FileError::Denied),
        }
    }
}

impl FileService {
    /// A deliberate, narrow return grant. This does not enqueue a send.
    /// Delivery still requires fresh authorization for the conversation.
    pub fn return_to_source(
        &self,
        actor: &PrincipalRef,
        file: &FileRevision,
        expires_at_ms: u64,
        operation_id: &str,
    ) -> Result<Grant, FileError> {
        self.observed(
            actor,
            Some(file),
            "return_to_source",
            self.with_consistent_access(|| {
                let (record, access) = self.visible(actor, file)?;
                let [source] = record.sources.as_slice() else {
                    return Err(FileError::Denied);
                };
                if actor != &record.owner
                    || !access.rights.contains(&FileRight::Reshare)
                    || !access.rights.contains(&FileRight::Deliver)
                    || access.expires.is_some_and(|end| expires_at_ms > end)
                {
                    return Err(FileError::Denied);
                }
                let recipient = self.store.stat(source, now_ms()?)?.owner;
                if actor == &recipient {
                    return Err(FileError::Denied);
                }
                let FileReply::Grant(grant) = self.control(
                    actor,
                    FileCommand::Share {
                        file: file.clone(),
                        grantee: recipient,
                        rights: vec![FileRight::Read, FileRight::Deliver],
                        expires_at_ms,
                        operation_id: operation_id.to_owned(),
                    },
                )?
                else {
                    return Err(FileError::Unavailable);
                };
                Ok(grant)
            }),
        )
    }
}

impl FileService {
    /// Called under the current WorkGraph holder lease. Each chunk rechecks
    /// the authority of the holder and of the initiating principal.
    pub fn read_range_for_work(
        &self,
        work: &FileWork<'_>,
        file: &FileRevision,
        offset: u64,
        length: u64,
    ) -> Result<Vec<u8>, FileError> {
        self.observed(
            work.holder,
            Some(file),
            "read_range_for_work",
            self.with_consistent_access(|| {
                self.ensure_for_work(file, work)?;
                self.authorize_for_work(file, FileRight::Read, work)?;
                Ok(self.store.read_range(file, offset, length, now_ms()?)?)
            }),
        )
    }
}
