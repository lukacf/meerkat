//! Hold a fresh order lease for each bounded operation. Never let a lease
//! escape into workspace reads, writes, digest verification or flushes.
use super::*;
use crate::file_host::FileHostError;
use meerkat::{WorkGraphService, WorkOrderId};
use meerkat_core::approval::review::ReviewedEntryCustody;
use meerkat_files::{FileCommand, FileReply, access::FileWork};

struct Delegated<C> {
    service: Arc<FileService>,
    actor: PrincipalRef,
    host: Arc<FileHost>,
    graph: WorkGraphService,
    id: WorkOrderId,
    // A cancelled call can outlive its future in a blocking worker.
    // Keep review custody until the final worker actually returns.
    custody: Arc<C>,
}

impl<C: Send + Sync + 'static> Delegated<C> {
    async fn held<T: Send + 'static>(
        &self,
        visit: impl FnOnce(&FileService, &PrincipalRef, &FileWork<'_>) -> Result<T, FileError>
        + Send
        + 'static,
    ) -> Result<T, FileHostError> {
        let custody = Arc::clone(&self.custody);
        let actor = self.actor.clone();
        self.host
            .with_file_work(&self.graph, &self.id, move |service, work| {
                let _custody = custody;
                if work.holder != &actor {
                    return Err(FileError::Denied);
                }
                visit(service, &actor, work)
            })
            .await
    }

    async fn io<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> Result<T, FileError> + Send + 'static,
    ) -> Result<T, FileHostError> {
        let custody = Arc::clone(&self.custody);
        tokio::task::spawn_blocking(move || {
            let _custody = custody;
            f()
        })
        .await
        .map_err(|_| FileHostError::Unavailable)?
        .map_err(FileHostError::File)
    }

    async fn metadata(
        &self,
        file: FileRevision,
        right: FileRight,
    ) -> Result<FileVersion, FileHostError> {
        self.held(move |svc, actor, work| {
            // Registering output requires an existing checkout. A refused
            // registration must not activate a temporary grant through Stat.
            if right == FileRight::Derive {
                svc.authorize_for_work(&file, right, work)?;
            }
            let FileReply::Version(ver) =
                svc.command_with_work(actor, FileCommand::Stat { file }, work)?
            else {
                return Err(FileError::Unavailable);
            };
            Ok(*ver)
        })
        .await
    }

    async fn checkout(
        &self,
        input: Checkout,
        mut after_first_chunk: Option<impl FnOnce() + Send + 'static>,
    ) -> Result<Value, FileHostError> {
        // Stat can activate the order's temporary grant.
        operation(&input.operation_id)?;
        let version = self.metadata(input.file, FileRight::Read).await?;
        let policy = self.host.workspace_policy().to_owned();
        let actor = self.actor.clone();
        let order = self.id.as_str().to_owned();
        let op = input.operation_id;
        let (copy, stream, version, op) = self
            .io(move || {
                let copy = WorkspaceCopy::open(&policy, &actor, &version.file, Some(&order), &op)?;
                let stream = copy.stage(&version)?;
                Ok((copy, stream, version, op))
            })
            .await?;
        let policy = self.host.workspace_policy().to_owned();
        let (copy, version) = if let Some(mut stream) = stream {
            while stream.offset < version.size_bytes {
                let offset = stream.offset;
                let length = self
                    .service
                    .limits()
                    .max_chunk_bytes
                    .min(version.size_bytes - offset);
                let file = version.file.clone();
                let bytes = self
                    .held(move |svc, _, work| svc.read_range_for_work(work, &file, offset, length))
                    .await?;
                let hook = after_first_chunk.take();
                stream = self
                    .io(move || {
                        stream.append(&bytes, length)?;
                        if let Some(pause) = hook {
                            pause();
                        }
                        Ok(stream)
                    })
                    .await?;
            }
            let (copy, version, stage) = self
                .io(move || {
                    let stage = stream.verify(&version.sha256)?;
                    copy.revalidate(&policy)?;
                    Ok((copy, version, stage))
                })
                .await?;
            let file = version.file.clone();
            let folder = copy.folder.clone();
            let result = self
                .held(move |svc, _, work| {
                    svc.with_consistent_access(|| {
                        svc.authorize_for_work(&file, FileRight::Read, work)?;
                        Ok(stage.publish(&folder))
                    })
                })
                .await?;
            self.io(move || {
                copy.finish(result, &version)?;
                Ok((copy, version))
            })
            .await?
        } else {
            (copy, version)
        };
        let policy = self.host.workspace_policy().to_owned();
        let file = version.file.clone();
        let receipt = self
            .io(move || {
                copy.revalidate(&policy)?;
                copy.receipt(version, op)
            })
            .await?;
        self.held(move |svc, _, work| svc.authorize_for_work(&file, FileRight::Read, work))
            .await?;
        Ok(receipt)
    }

    async fn register(&self, input: RegisterResult) -> Result<Value, FileHostError> {
        let version = self.metadata(input.file.clone(), FileRight::Derive).await?;
        let policy = self.host.workspace_policy().to_owned();
        let actor = self.actor.clone();
        let order = self.id.as_str().to_owned();
        let limits = self.service.limits();
        let (request, mut file) = self
            .io(move || {
                input.prepare(
                    &version,
                    &policy,
                    &actor,
                    Some(&order),
                    limits.max_file_bytes,
                )
            })
            .await?;
        let size = request.size_bytes;
        let mut pending = self
            .held(move |s, a, w| s.begin_result(a, Some(w), request))
            .await?;
        if pending.needs_stream() {
            while pending.offset() < size {
                let count = usize::try_from(limits.max_chunk_bytes.min(size - pending.offset()))
                    .map_err(|_| FileError::TooLarge)?;
                let (next_file, bytes) = self
                    .io(move || {
                        let mut bytes = vec![0; count];
                        file.read_exact(&mut bytes)
                            .map_err(|_| FileError::Integrity)?;
                        Ok((file, bytes))
                    })
                    .await?;
                file = next_file;
                pending = self
                    .held(move |s, a, w| s.append_result(a, Some(w), pending, &bytes))
                    .await?;
            }
            self.io(move || match file.read(&mut [0]) {
                Ok(0) => Ok(()),
                _ => Err(FileError::Integrity),
            })
            .await?;
        }
        let service = Arc::clone(&self.service);
        let verified = self
            .io(move || service.verify_pending_result(pending))
            .await?;
        let reply = self
            .held(move |s, a, w| s.publish_result(a, Some(w), verified))
            .await?;
        serde_json::to_value(reply).map_err(|_| FileHostError::Unavailable)
    }
}

impl Checkout {
    pub(crate) async fn execute_for_work(
        self,
        service: Arc<FileService>,
        actor: PrincipalRef,
        host: Arc<FileHost>,
        graph: WorkGraphService,
        id: WorkOrderId,
        custody: ReviewedEntryCustody,
    ) -> Result<Value, FileHostError> {
        Delegated {
            service,
            actor,
            host,
            graph,
            id,
            custody: Arc::new(custody),
        }
        .checkout(self, None::<fn()>)
        .await
    }
    #[cfg(test)]
    #[allow(
        dead_code,
        reason = "Only the test partition containing file_host uses this hook"
    )]
    pub(crate) async fn execute_for_work_test(
        self,
        service: Arc<FileService>,
        actor: PrincipalRef,
        host: Arc<FileHost>,
        graph: WorkGraphService,
        id: WorkOrderId,
        pause: impl FnOnce() + Send + 'static,
    ) -> Result<Value, FileHostError> {
        Delegated {
            service,
            actor,
            host,
            graph,
            id,
            custody: Arc::new(()),
        }
        .checkout(self, Some(pause))
        .await
    }
}
impl RegisterResult {
    pub(crate) async fn execute_for_work(
        self,
        service: Arc<FileService>,
        actor: PrincipalRef,
        host: Arc<FileHost>,
        graph: WorkGraphService,
        id: WorkOrderId,
        custody: ReviewedEntryCustody,
    ) -> Result<Value, FileHostError> {
        Delegated {
            service,
            actor,
            host,
            graph,
            id,
            custody: Arc::new(custody),
        }
        .register(self)
        .await
    }
}
